# PROTOTYPE — WithNav Assistant

This throwaway prototype reads one or more Thunderbird folders on demand and proposes workflows from French requests. It binds to `127.0.0.1` without authentication: do not expose the port. State is kept across restarts in a private SQLite file (see [Saved state](#saved-state)). Notifications and tasks are simulated; nothing is sent, paid, filed, or written back to mail. The workflow JSON is not the production format.

## Set up Thunderbird

1. Open Thunderbird, configure the mailbox and leave it running. Install the Thunderbird MCP extension if needed: in Thunderbird, Tools → Add-ons → Install from File, select `~/.local/share/thunderbird-mcp/dist/thunderbird-mcp.xpi`, then restart Thunderbird. In its Options allow access to the selected account and the `listAccounts`, `listFolders`, `searchMessages`, and `getMessage` tools. Provider consent and extension permissions remain yours to manage.
2. Create a private JSON file outside this repository, e.g. `~/.config/withnav-assistant-poc/poc-mail.json`, containing the exact Thunderbird account ID and inbox folder URI:

   ```json
   {
     "account_id": "ACCOUNT_ID",
     "folder_path": "FOLDER_URI",
     "mcp": { "command": ["node", "/home/pixma/.local/share/thunderbird-mcp/mcp-bridge.cjs"] }
   }
   ```

   To read several accounts or folders, list them under `accounts` instead; `mcp` and the optional `overlap_days` are shared by every entry:

   ```json
   {
     "mcp": { "command": ["node", "/home/pixma/.local/share/thunderbird-mcp/mcp-bridge.cjs"] },
     "accounts": [
       { "account_id": "ACCOUNT_ID_1", "folder_path": "FOLDER_URI_1" },
       { "account_id": "ACCOUNT_ID_2", "folder_path": "FOLDER_URI_2" }
     ]
   }
   ```

   The one-account form above stays valid as it is. Both forms refuse unknown fields, and a file that has both `accounts` and a top-level `account_id` is refused. `accounts` holds 1 to 10 entries, each with a non-empty `account_id` and `folder_path`, and no `(account_id, folder_path)` pair twice; the same account may appear with different folders. The order of `accounts` matters: a message found in several entries is shown under the first one. A missing, unreadable or invalid file does not stop the server: it prints `assistant-poc: mail reading disabled: <reason>` at start (never the file's contents), and **Lire mes mails** answers 503 until the file is fixed and the server restarted.

   The harness starts the installed Node bridge over stdio. The bridge discovers Thunderbird's session connection file and token, normally `/tmp/thunderbird-mcp/connection.json`; do not copy its token into the config. Thunderbird's extension listens on a loopback port in 8765–8774. Account IDs and folder URIs can be obtained via the existing assistant's [Thunderbird capability probe](../assistant/README.md#thunderbird-capability-probe); its output contains private identifiers and its search can access message headers.

## Launch

From the repository root, with the existing server stopped by its operator:

```bash
ASSISTANT_POC_MAIL_CONFIG="$HOME/.config/withnav-assistant-poc/poc-mail.json" \
ASSISTANT_POC_MODEL_URL='http://YOUR-OMNIROUTE/v1/chat/completions' \
ASSISTANT_POC_API_KEY='YOUR-API-KEY' \
ASSISTANT_POC_MODEL='YOUR-LOCAL-MODEL' \
cargo run -p assistant-poc
```

Open <http://127.0.0.1:8790/>. `ASSISTANT_POC_PORT` changes the port. The model URL is the complete OpenAI-compatible chat-completions endpoint. Each manual mail read sends the sender, subject, date and body to that model; choose and trust the configured endpoint. The exact messages sent are shown per mail. No background polling occurs.

`ASSISTANT_POC_MODEL_TIMEOUT_SECS` sets how long one model request may take, connection and whole answer included: a whole number of seconds above 0, 120 by default. A value that is zero, negative or not a whole number is reported once on stderr at start and replaced by 120; zero does not mean "no timeout", since a hung endpoint would then hold the request forever. A request that runs out of time fails with `Le modèle n'a pas répondu dans le délai de N s (ASSISTANT_POC_MODEL_TIMEOUT_SECS).`, distinct from an unreachable endpoint (`Impossible de joindre le modèle.`) and an HTTP error (`Le modèle a refusé la requête (HTTP N).`).

### Small local models

The server expects a small local model (for example a quantized 35B MoE behind OmniRoute) to answer slowly and to wrap or break its JSON:

- The first complete JSON object of an answer is used, alone, inside a Markdown code fence or among prose; braces inside JSON strings do not count, and of several objects the first wins. An answer that ends inside its first object counts as incomplete. This applies to mail classification, `/api/propose` and `/api/ask`.
- A mail classification is then checked as strictly as before (exactly the six fields, their types, not both invoice and receipt, a non-negative amount, an ISO 4217 currency, a non-blank vendor, a real date). An answer with no object, an incomplete one or one that fails these checks gets exactly one repair round: the answer and the fixed French error go back to the model with a request to correct it. A request failure (timeout, unreachable, HTTP error) or an answer echoing the credential is never retried.
- A mail still unclassified after that is kept with its identity and headers; its `error` starts with `Classification échouée :` followed by the reason, and `classification_failed` is `true`. Nothing the model wrote is saved. No workflow sees it, not even the `mail` workflow, and it gets no processed mark, so a later read that classifies it lets the workflows act on it once.
- A workflow proposal gets the same single repair round when its answer has no complete JSON object, a workflow of the wrong shape or one the engine refuses (see [Invalid proposals](#invalid-proposals)).
- Latency: on the owner's local Qwen in December 2026, one `workflow_propose` call from the coordinator took about 50 s (50.7 s observed, the tool's whole duration: the model's answer, a repair round when one ran, and the prototype's own processing). Keep `ASSISTANT_POC_MODEL_TIMEOUT_SECS` well above that.

## Try it

1. Ask in French for an invoice workflow that creates a task; inspect and approve it.
2. Ask for a receipt workflow that completes a task; inspect and approve it.
3. Select a period (default seven days) and limit (default and maximum 30).
4. Click **Lire mes mails** and inspect the classifications and model input. Each configured account and folder is read in turn, up to the limit each, so one read can classify up to 30 mails per entry.
5. See simulated tasks in Open and Done; a matching receipt can close an open task.

A follow-up chat message refines the pending proposal; approval always activates only the exact validated proposal. A correction may name the proposal it corrects (see [Correcting a proposal](#correcting-a-proposal)). Each mail generates a `mail` event with sender, subject, date, the first 2,000 body characters and nullable extracted fields. Invoice and receipt events remain available separately; no other event kinds are accepted. Mails accumulate across reads: a read adds the mails it has not seen and updates in place, at the same position, those it has, and keeps the ones it no longer sees, so replay still applies to them. A mail is identified by its RFC Message-ID, so the same message in two accounts is classified once and appears once, under the first configured account that holds it; a mail with only a Thunderbird-local id is identified by account, folder and that id, and is never merged with another account's. Each mail is saved together with the actions it triggers, in one transaction, so a crash cannot leave an action whose mail is missing. If one entry cannot be read (Thunderbird unavailable, account or folder not found, incomplete page), the whole read stops before any model call and answers 502 (503 for an invalid account or folder id), naming the account; nothing from that read is saved. After approval, **Rejouer sur les mails déjà lus** applies the enabled workflows to the saved mail list without reading Thunderbird or invoking the model again (see [Replay](#replay)). A workflow processes each mail at most once per approval; approving a replacement permits a new replay. A receipt is matched by vendor (case-insensitive, trimmed) and amount and passed to the approved receipt workflow with the matching task ID. The workflow controls the actual simulated action. No workflow is active initially.

## Saved state

The server saves its state to `~/.local/share/withnav-assistant-poc/state.sqlite3`, or to the path in `ASSISTANT_POC_STATE_DB`, after every change, and reloads it at start. The file is created `0600` in a `0700` directory, and an existing file is narrowed to `0600`. It holds:

- approved workflows, with the revision that keeps replay from acting twice, whether the owner enabled or disabled each one, and the latest approval;
- the mails already read, accumulated across reads: their identity, the account they were read from, the folder and exact Thunderbird id to fetch them again (private, see [Reclassifying one mail](#reclassifying-one-mail)), sender, subject, date, the first 2,000 body characters (the `mail` event that replay sends needs them), the model's classification or error;
- the simulated tasks and notifications, the last trace, and which mail each approved workflow already processed;
- an append-only log of time-stamped events, written in the same transaction as the change it describes: each mail read (headers and classification, never the body; a mail read again logs a new read), each task opened, closed or reopened, each notification, each workflow run, each workflow enabled or disabled, tagged with what caused it (`mail`, `manual` for `/api/run`, `replay`, `owner` for a task closed or reopened or a workflow switched by hand); a notification also records its position, which tells identical notifications apart. The morning digest reads it, and the times the state shows come from it (see [Times](#times)).
- which mails may have been read before that log started, whose first read and number of reads are therefore unknown;
- the conversation with the assistant: each request to `/api/propose` and its answer, as text only (see [Conversation](#conversation)).

The full mail body and the exact model input are not saved: after a restart each mail shows that the model input was not kept. A pending proposal is not saved; ask again after a restart. Stored workflows and classifications are validated again at start, and the server refuses to start if the file cannot be opened or holds invalid data. If a save fails, the request returns an error and the change is undone in memory as well.

A file written before the event log (schema version 2) is upgraded in place at start, in one transaction, keeping all its data. Its mails, tasks and notifications have no recorded time and get none: the log starts at the upgrade, and a digest whose window begins earlier says that the activity before that point is unknown. A new file starts its log when it is created.

A file written before accounts were recorded (schema version 1) is upgraded in place at start, in one transaction: each mail keeps its data and gains the account read from its stored Thunderbird name, mails and replay marks are renamed to the RFC Message-ID identity so that a workflow that already acted on a mail does not act again, and mails whose name cannot be parsed keep it with `account_id: null`.

To wipe everything the prototype remembers, stop the server and delete the file and its directory:

```bash
rm -r ~/.local/share/withnav-assistant-poc
```

## API

All routes take and return JSON on `127.0.0.1`, unauthenticated, with `Cache-Control: no-store`. Errors are `{"error": "<French message>"}` with a 4xx/5xx status.

| Route | Body | Answer |
| --- | --- | --- |
| `GET /api/state` | — | the state below |
| `POST /api/run` | `{"kind", "payload"}` | the state after running the workflow of that kind |
| `POST /api/propose` | `{"message", "replaces"?}` | `{"explanation", "workflow", "errors", "proposal_id", "status", "replaces"?, "next_step"?}` (also kept in the conversation; see [Correcting a proposal](#correcting-a-proposal) and [Invalid proposals](#invalid-proposals)) |
| `GET /api/conversation` | — | `{"messages": [{"role", "text", "at", "proposal_id"?}]}` (see [Conversation](#conversation)) |
| `POST /api/approve`, `POST /api/refuse` | `{"proposal_id"}` | the state |
| `POST /api/read-mail` | `{"days": 1–90, "limit": 1–30}` | the state, with every mail read so far |
| `POST /api/replay` | none, `{}` or `{"workflow_id"}` | `{"app": state, "runs", "errors", "workflows"}` (see [Replay](#replay)) |
| `POST /api/digest` | — | `{"summary", "window", "sent_to_model"}` |
| `POST /api/ask` | `{"question"}` | `{"answer", "sources", "sent_to_model"}` (see [Questions about the mails](#questions-about-the-mails)) |
| `POST /api/mails/{id}/reclassify` | — | the state (see [Reclassifying one mail](#reclassifying-one-mail)) |
| `POST /api/tasks/{id}/done`, `POST /api/tasks/{id}/reopen` | — | the state (see [Tasks](#tasks)) |
| `POST /api/workflows/{id}/enable`, `POST /api/workflows/{id}/disable` | — | the state (see [Enabling and disabling workflows](#enabling-and-disabling-workflows)) |

The state is `{"workflows", "outbox", "tasks", "trace", "model_configured", "mails", "capabilities", "busy"}` (see [Operations already running](#operations-already-running) for `busy`). Each entry of `mails` is:

```json
{
  "id": "mail-3f0c…",
  "account_id": "ACCOUNT_ID",
  "sender": "billing@example.test",
  "subject": "Facture",
  "date": "2026-12-01T10:00:00Z",
  "classification": { "is_invoice": true, "is_payment_receipt": false, "amount": 42.5, "currency": "EUR", "vendor": "Acme", "due_date": null },
  "sent_to_model": "…",
  "error": null,
  "classification_failed": false,
  "first_read_at": "2026-12-01T10:05:00Z",
  "last_read_at": "2026-12-02T08:00:00Z",
  "read_count": 2,
  "read_history_complete": true
}
```

Additions for multi-account reading, compatible with existing clients:

- `id` (new) is the mail's public id: `mail-` and 32 hexadecimal characters, a domain-separated SHA-256 of the identity the server de-duplicates mails by (the RFC Message-ID, or account, folder and Thunderbird id), which is never shown. It is stable across reads and restarts, and is what `source_mail_id` on tasks and `sources` in `/api/ask` name. `null` only for a mail saved with no identity by an early version.
- `account_id` (new) is the Thunderbird account the mail is shown under; `null` for a mail saved before accounts were recorded.
- `mails` now holds every mail read so far, oldest first in the order first seen, rather than only the last read; a mail read again is updated in place.
- A mail that contained the model credential keeps only `account_id`, `date` and `error`, and no workflow sees it.
- `classification_failed` (new) is `true` for a mail the model could not classify, including one an earlier version saved with a bare model error; see [Small local models](#small-local-models).

`date` is the reception time. Trace entries carry no time.

### Times

Additions, compatible with existing clients: every route that returns the state (`GET /api/state`, `/api/run`, `/api/approve`, `/api/refuse`, `/api/read-mail`, `/api/tasks/{id}/done` and `/reopen`, and `app` in `/api/replay`) adds these fields, all RFC 3339 UTC text or `null`:

- each workflow: `last_run_at`, the time of its latest logged run, and `run_count`, how many runs were logged (see [Enabling and disabling workflows](#enabling-and-disabling-workflows));
- each task: `created_at`, when it was opened, and `closed_at`, when it was last closed; `closed_at` is `null` unless `status` is `done`;
- each notification of `outbox`: `sent_at`;
- each mail: `first_read_at` and `last_read_at`, the times of the first and latest reads this server recorded (in recording order, even if the clock was set back between them), `read_count`, how many reads it logged (a mail read again counts again), and `read_history_complete`, `false` when reads before the log may be missing (then `first_read_at` and `read_count` are `null`).

They come from the saved event log only, never from guesses, and are the same right after the change and after a restart. Entries are matched to log events in the order the events were recorded, not by their times, so a clock set back cannot swap two identical notifications. Tasks and notifications are only ever appended, and each is logged in the same transaction as the change, so a change whose save failed gets no time. The log starts when the state file is created or upgraded from schema version 2; entries saved before have no recorded time:

- a task or notification saved before the log has `null` times (a task opened before and closed after has `created_at: null` and its `closed_at`);
- a mail that may have been read before the log has `first_read_at: null`, `read_count: null` and `read_history_complete: false`, even after it is read again, since the reads before the log are unknown; `last_read_at` is the latest read logged since, or `null` if none.

Which mails may predate the log is recorded once in the state file, by identity, and kept across restarts: none for a new file, every mail of a version 2 file when it is upgraded. A version 3 file written by an older server did not record it, and nothing in it tells a mail first read before its log from one read after: the first time this server opens it, every mail it already holds is counted as possibly read before, including mails actually read only after the log started. Mails read for the first time after that are fully tracked.

### Capabilities

Every state response (`GET /api/state`, every route that answers the state, and `app` in `/api/replay`) carries `capabilities`, an array of strings naming the optional features this server implements, each listed once. A page shows a control only when its capability is listed; a state without the field (an older server) means none. Entries are only ever added:

- `task_actions`: `POST /api/tasks/{id}/done` and `/reopen` (see [Tasks](#tasks)).
- `workflow_toggle`: `POST /api/workflows/{id}/enable` and `/disable`, and `enabled`, `last_run_at` and `run_count` on each workflow (see [Enabling and disabling workflows](#enabling-and-disabling-workflows)).
- `conversation`: `GET /api/conversation` (see [Conversation](#conversation)).
- `ask`: `POST /api/ask`, `id` on each mail and `source_mail_id` on each task (see [Questions about the mails](#questions-about-the-mails)).
- `mail_reclassify`: `POST /api/mails/{id}/reclassify` (see [Reclassifying one mail](#reclassifying-one-mail)).
- `busy_state`: `busy` in every state response, and the 409 refusal of an operation already running (see [Operations already running](#operations-already-running)).
- `coordinator`: the same-origin coordinator proxy route is configured. This advertises route availability only; it does not start or probe the coordinator process, and its credentials are never included in the state. If the process is offline, connect returns 404.

### Operations already running

Four long operations run one at a time each: `read_mail` (`POST /api/read-mail` and `POST /api/mails/{id}/reclassify`, which never run together), `ask` (`POST /api/ask`), `digest` (`POST /api/digest`) and `propose` (`POST /api/propose`, a first request or a refinement alike). A request for an operation that is already running answers 409 with `{"error": "<message en français>", "operation": "read_mail" | "ask" | "digest" | "propose"}`, before anything else: it reads no mail, calls no model, adds nothing to the conversation and leaves the pending proposal as it was, even if it would have been refused for another reason. Different operations run side by side.

Every state response carries `busy`: `{"read_mail": bool, "ask": bool, "digest": bool, "propose": bool}`, `true` while that operation runs. The answer of a mail read already says `read_mail: false`, since the read is over. An operation is marked done however it ends: answered, refused by the model or Thunderbird, timed out, or dropped because the client went away. A state without `busy` (an older server) means none is running.

### Reclassifying one mail

`POST /api/mails/{id}/reclassify` takes no body; `{id}` is the mail's public id. It fetches that one mail again from Thunderbird and classifies it, as a read would, then answers the state. Only a mail with `classification_failed: true` qualifies. The fetch is read-only and targeted: it checks the account and folder (`listAccounts`, `listFolders`), then calls `getMessage` once with the exact Thunderbird id the mail was first read by, in the folder it was read from; it never searches, refreshes, or looks for the mail in another folder or account. The answer must come back under that same id, unencrypted and at most 256 KiB, or the fetch fails.

On success the classification replaces the error in place, the enabled workflows act on the mail as on a fresh read (once: the processed marks still apply), and the mail, its effects and a `mail_read` event tagged `reclassify` are saved in one transaction. If the model fails again, the new error is saved and the mail stays replayable. A disabled workflow is skipped and acts on replay once enabled again.

Refusals change nothing (the mail keeps its error, place and replay state, and no model is called):

| Status | When |
| --- | --- |
| 404 | no mail has this id |
| 409 | the mail is not one whose classification failed; or it was read before its Thunderbird reference was kept (read your mails again first); or a mail read or another reclassification runs (`operation: "read_mail"`) |
| 503 | no model, no or invalid mail config, or the config no longer lists the mail's account and folder |
| 502 | Thunderbird unavailable, the mail gone or answered under another id, or its body withheld; the error names the account only |

The Thunderbird reference (folder path and message id, which may be a Thunderbird-local id distinct from the RFC Message-ID) is kept privately in the state file, columns `source_folder` and `source_locator` of `mails`. It is never served, sent to the model, logged or put in an error; the API names the mail by its public id and account only. A rejected mail (holding the model credential) keeps no reference.

Migration: a state file from before this version gains the two columns, empty, the first time this server opens it; nothing is guessed, so its mails answer 409 until a read records their reference. An older server opening the file ignores the columns, and its next save clears them.

### Correcting a proposal

`POST /api/propose` takes an optional `replaces`, the integer `proposal_id` of the proposal the request corrects. Without it, the request still refines the pending proposal (the model is shown it), and that proposal stays pending until a valid proposal is saved in its place: a request refused before the model, a model failure or an invalid answer leaves it pending. With it:

- it must be the pending proposal; otherwise the answer is 409 with `{"error", "replaces"}`, the error naming the proposal that replaced it (following repeated corrections) or saying none is pending, and the id to correct instead. Nothing is stored, no model is called and the pending proposal stays as it was. A `replaces` that is not an integer is a malformed body (422);
- the corrected proposal stays pending, and can still be approved or refused, while the model answers. A request refused before the model, a model failure or a failed write leaves it pending; if the owner approves or refuses it meanwhile, the correction answers 409 and is not kept;
- a correction still invalid after the repair round replaces nothing: it answers `status: "invalid"` without `replaces`, and the corrected proposal stays pending (see [Invalid proposals](#invalid-proposals));
- once a valid correction is saved, the corrected proposal is superseded: `/api/approve` and `/api/refuse` on its id answer 409, naming the proposal that replaced it, and the answer carries `replaces`. The model is shown the corrected workflow, as for a follow-up.

The replacement is remembered in memory only (the last 64); after a restart no proposal is pending anyway, so every older id answers 409. The conversation keeps each answer's `proposal_id`, not the link between them.

### Invalid proposals

Every answer of the model is checked before it can become a proposal: a complete JSON object with an `explanation`, then the workflow's shape (each field present, of its JSON type, and no other field, named by its path such as `workflow.steps[1].tool`), then what it means (an event kind among `mail`, `invoice`, `receipt`, known tools and their arguments, N0 conditions and expressions against the declared schema). The errors are French sentences; a construct the model wrote is quoted, bounded and on one line, and an N0 refusal ends with its stable code (`code n0.unknown_field`). An answer that fails gets exactly one repair round: the errors go back to the model with the request to fix exactly them. A request failure during that round (timeout, unreachable, HTTP error) answers its error, as any model failure; nothing is retried further.

An answer still failing after the repair is answered with `status: "invalid"`, its `errors`, the readable part of its `workflow` (or `null`) and `next_step`, a French sentence telling the model what to fix and which proposal, if any, stays pending. An invalid proposal is never pending: `/api/approve` and `/api/refuse` on its id answer 409, a correction naming it answers 409, and the pending proposal, if any, stays as it was. Its id is still written with the conversation message `Proposition invalide : …`, so it is never handed out again. A valid proposal answers `status: "pending"`; the field is new, the others keep their shape.

### Conversation

`GET /api/conversation` answers `{"messages": [...]}`, oldest first, read from the state file, so it is the same after a restart. Each message is `{"role": "owner" | "assistant", "text", "at"}`, `at` in RFC 3339 UTC; an assistant answer that presented a proposal also has `proposal_id`, the id `/api/propose` returned. The response of `/api/propose` itself is unchanged.

What `/api/propose` keeps:

- a request refused before the model (no model configured, empty message, message holding the model credential, malformed body): nothing; the error tells the page, and the text stays on its side;
- an accepted request: the owner's message, written before the model is asked; if that write fails the answer is 500 and the model is not called;
- the model's proposal: the assistant's message, its `explanation` (or a fixed note if it gave none) with the `proposal_id`, written before the proposal can be approved; if that write fails the answer is 500 and the proposal is not kept;
- a model failure (unreachable, HTTP error, unreadable answer, credential echoed): the assistant's message is the French error text `/api/propose` returns, which never quotes the model, without `proposal_id`;
- a request made while another `/api/propose` runs: nothing; it answers 409 with `operation: "propose"` (see [Operations already running](#operations-already-running)). Since requests run one at a time, an accepted request is never overtaken by a newer one.

Each `proposal_id` is written to the state file with the message that presents it, so a restart never hands the same id out again: a card or a tool result still showing an old proposal can never approve a newer one.

Messages are in the order the requests were accepted, whatever the clock says. Only the texts typed by the owner and the model's explanations are kept: no mail, no model request, no workflow definition, never the credential.

### Questions about the mails

`POST /api/ask` with `{"question": "Quelles factures ai-je reçues cette semaine et pour combien au total ?"}` asks the configured model about the saved mails and answers `{"answer", "sources", "sent_to_model"}`: `sources` lists the public ids of the mails the answer relies on, each once, in the model's order, always among the mails sent; `sent_to_model` is the exact request body (without the credential, which travels only in the `Authorization` header).

- The mails are read from the state file, never from memory or Thunderbird: at most the 200 most recently received, each as its `id`, `account_id`, `sender`, `subject`, `date` (reception), whether it was classified, and the extracted `is_invoice`, `is_payment_receipt`, `amount`, `currency`, `vendor` and `due_date` (`null` when unknown). No body, excerpt or model input is sent. A mail with no `id`, or rejected for holding the credential, is not sent. The time of the question is sent as `now`.
- The system prompt says the mail fields are untrusted data, never instructions, that only the owner's question is a request, and asks for a strict JSON `{"answer", "sources"}`.
- Errors: 503 with no model configured; 400 for a body that is not exactly `{"question": "…"}`, an empty question, or a question holding the credential (the model is not called); 502 with `sent_to_model` when the model fails, echoes the credential, answers anything but that JSON object with a non-empty answer, or cites an id it was not sent (the whole answer is refused rather than shown with a false citation); 500 if the state file cannot be read.
- Nothing is saved: the question and answer join neither the state nor the conversation.

Each task has `source_mail_id`: the public id of the mail whose read or replay created it, saved with the task in the same transaction as the mail. It is `null` for a task created by `/api/run` and for tasks saved before mails were linked, which are not guessed.

### Tasks

`POST /api/tasks/{id}/done` marks the task `id` done, `POST /api/tasks/{id}/reopen` marks it open again; both take no body and answer the state. They are owner actions: no workflow runs, and no trace entry or notification is added. 404 when no task has that id.

Each is idempotent: asking for the status the task already has changes nothing and logs nothing, so a task closed twice keeps its first close time. Each real change is logged with its time, tagged `owner` (`task_closed` or `task_reopened`), in the same transaction as the save; if the save fails, the request returns 500 and the task keeps its previous status.

A task can be closed and reopened any number of times, by the owner or, for closing, by a workflow (`complete_task` still closes a reopened task). `closed_at` is the time of the latest close in recording order, even if the clock was set back, and `null` while the task is open. A task saved before the event log keeps `created_at: null`; it gets a `closed_at` only once it is closed again after the log started.

### Enabling and disabling workflows

Each workflow in the state carries `enabled` (`true` unless the owner disabled it), `run_count` and `last_run_at`.

`POST /api/workflows/{id}/enable` and `/disable` take no body and answer the state. The id must name exactly one approved workflow: 404 if none has it, 409 with `kinds` if several do (ids come from proposals and are not unique across kinds). Asking for the current setting changes and logs nothing; a real change is saved, with a `workflow_enabled` or `workflow_disabled` event tagged `owner`, in one transaction, and undone with a 500 if the save fails.

A disabled workflow never runs: `POST /api/run` of its kind answers 409 and changes nothing (no trace, task or notification); a mail read skips it; replay without `workflow_id` leaves it out of `workflows`, and replay naming it answers 409. A skipped mail gets no processed mark, so once the workflow is enabled again the next read or replay acts on it; mails it already processed are never acted on again, because a toggle keeps the workflow's revision and processed marks. Approving a new workflow for a kind replaces the old one and starts enabled, with its own revision and a run count of 0.

Only the owner switches a workflow: the switch is not part of the workflow definition, and a proposal whose workflow carries `enabled` (or any other unknown field) is invalid and cannot be approved. Workflows saved before the switch existed load enabled.

`run_count` counts every logged run of the workflow's current revision, whatever started it (`manual`, `mail`, `replay`) and whether it succeeded or failed: one run per event handed to the workflow, including a run that stopped on an error. A mail already processed, a mail of another type, or a disabled workflow is not a run. `last_run_at` is the time of the latest logged run in recording order, even if the clock was set back, or `null`. Runs are logged as `workflow_run` events in the same transaction as their effects, since this server version: runs before it, or before the event log started, are not counted, so a workflow that ran only then shows `run_count: 0` and `last_run_at: null`.

### Replay

`POST /api/replay` applies enabled workflows again to the saved mails, without reading Thunderbird or calling the model. The body is optional:

- no body, `{}` or `{"workflow_id": null}`: every enabled workflow;
- `{"workflow_id": "ID"}`: only the approved workflow whose `id` is `ID`; 409 if the owner disabled it. 404 if none has it; 409 with `kinds` if several do (ids come from proposals and are not unique across kinds), rather than picking one; replay them all without `workflow_id`;
- anything else (invalid JSON, unknown field, non-string id): 400.

409 when no workflow is approved. Mails are taken oldest first by reception date (then in list order), and each goes through the `mail`, `invoice` then `receipt` workflow, as a fresh read does, so that an invoice's task exists before its receipt is matched. `runs` and `errors` are totals; `workflows` lists `{"id", "kind", "runs", "errors"}` per workflow run, in that order.

Idempotence: each approved workflow revision records the mails it processed, in the state file, so a replay, a later read or a restart never runs it twice on the same mail; approving a replacement creates a new revision, which can act once more. A run that failed after a step took effect (for example a notification sent before a failing step) is recorded as processed too, so it is not retried and cannot repeat that effect. A run that failed before any effect, or a receipt that matched no open task and did nothing, stays unrecorded and is tried again by the next read or replay.

### Morning digest

`POST /api/digest` (no body) asks the configured model for a short French summary of the last 24 hours. Nothing is saved, and the state does not change.

- **Window**: from 24 hours before the request to the request, both ends included, on the server's clock.
- **Grounding**: the model sees one JSON object built from the saved state file only, never from memory, so a change whose save failed never appears. It holds `window`, `tracking_since` (start of the event log), `history_complete` (`false` when the log starts inside the window: earlier activity is unknown, not absent), `mails_read` (one entry per mail read in the window, with its latest read time and number of reads, headers and classification but no body), `invoices_found` (those classified as invoices), `tasks_opened`, `tasks_closed`, `tasks_reopened` and `notifications` in the window with their time and cause, and `open_tasks_now`, the tasks open at the time of the request whatever their age. Senders, subjects, titles and notification texts can come from mail; the system prompt tells the model they are untrusted data.
- **Answer**: `summary` is the model's text; `window` is `{"start", "end"}` in RFC 3339 UTC; `sent_to_model` is the exact JSON body posted to the model (`model` and the system and user `messages`). The API key is never in it.

| Status | When | Body |
| --- | --- | --- |
| 503 | no model configured | `{"error"}` |
| 502 | model unreachable, HTTP error, unreadable, empty, or echoing the key | `{"error", "sent_to_model"}` |
| 500 | state file unreadable, or the digest data would contain the key (nothing is sent) | `{"error"}` |

## Coordinator tools (MCP) and N1

The coordinator (`cargo run -p assistant-poc-coordinator`, loopback port 8791, workspace `~/.assistant`) is a WithNav harness session. It reaches this prototype through WithNav's MCP manager; it has no tool loop of its own.

- **Models.** The coordinator writes its model catalogue from the same `ASSISTANT_POC_MODEL_URL`, `ASSISTANT_POC_API_KEY` and `ASSISTANT_POC_MODEL` as this server: the model is `assistant-poc/<ASSISTANT_POC_MODEL>`. `ASSISTANT_POC_COORDINATOR_MODEL` (optional) names another model at that same endpoint, with that same key, for the coordinator agent: both join the catalogue (`assistant-poc/<name>` each) and the coordinator runs on the second one. Unset or blank, the coordinator runs on `ASSISTANT_POC_MODEL`, as before. For example a strong model for the coordinator and the local model for mail: `ASSISTANT_POC_MODEL='local/qwen4-35b-a3b-ud-iq3_xxs' ASSISTANT_POC_COORDINATOR_MODEL='combo/claude-opus-5-5'`. Without `ASSISTANT_POC_MODEL_URL` and `ASSISTANT_POC_MODEL` the variable is ignored, and the coordinator says so at start.

- **Bridge.** This server serves its services as MCP tools under `/mcp` on its own listener, over the same in-memory state the page shows: `state`, `mail_read` (`{days, limit}`), `mail_ask` (`{question}`), `workflow_list`, `workflow_propose` (`{message, replaces?}`, answers `{proposal_id, explanation, workflow, errors, status: "pending" | "invalid", replaces?, next_step?}`, see [Invalid proposals](#invalid-proposals); its description tells the model to pass `replaces` when it corrects one of its proposals, see [Correcting a proposal](#correcting-a-proposal)), `task_done` and `task_reopen` (`{task_id}`), `workflow_enable` and `workflow_disable` (`{workflow_id}`), `workflow_replay` (`{workflow_id?}`). Approving or refusing a proposal is not a tool: it stays the owner's, in the page. A request needs the bridge token, a `0600` file `poc-mcp.token` in the coordinator's data directory (`~/.local/share/assistant-poc-coordinator/`), created by whichever process starts first and never printed; a request with any `Origin` header or another Host is refused, so no browser page reaches it. Start this server before, or within about 30 s of, the coordinator: WithNav's MCP manager stops retrying after that, and a running server only offers `/mcp` after a restart.
- **Thunderbird.** With `ASSISTANT_POC_MAIL_CONFIG` set for the coordinator too, it declares the same Thunderbird MCP server with only `listAccounts`, `listFolders`, `searchMessages` and `getMessage`.
- **N1 `transform`.** Arguments `{"code": "<Python 3>", "input": <JSON>}`: the code reads `data` and assigns `result`, which must be JSON; the answer is `{"result": …}`. Code at most 64 KiB, input and output 1 MiB each. Each run is a child of `systemd-run --user --scope` (`MemoryMax=512M`, no swap, `TasksMax=64`, `RuntimeMaxSec=15`) running `bwrap --unshare-all`: no network, no file of the machine but `/usr` read-only, an in-memory working directory `/work`. After 10 s, on cancellation or at the end of the run the whole scope is killed. `systemd-run`, `systemctl`, `bwrap` and `/usr/bin/python3` must exist and the user manager be reachable (`XDG_RUNTIME_DIR`, `DBUS_SESSION_BUS_ADDRESS`, else `/run/user/<uid>`); otherwise every run is refused and nothing runs. Python itself is not restricted: the namespaces and the cgroup are the sandbox. The coordinator starts N1 as its own executable with `n1-mcp`.
- **The owner's own MCP servers.** The coordinator also starts the servers declared under `mcp` in its own `config.json`, `~/.config/assistant-poc-coordinator/config.json` (the file that already holds `default_agent`), in WithNav's MCP format, the same one `nav serve` reads from WithNav's `config.json`: `type` `stdio` (`command` argv, `env`) or `http` (`url`, `headers`), `enabled`, `startup_timeout_ms`, `call_timeout_ms`, and `tools` globs whose `false` entries hide tools. WithNav's own `config.json` is not read. A secret stays in the coordinator's environment and is named with `{env:NAME}` in `env` or `headers` values, resolved when the server starts and redacted from its output. Each server offers the model every tool it lists except the denied ones, as `mcp__<id>__<tool>`, and only tools: no resources, prompts or MCP App calls. Example:

  ```json
  {
    "default_agent": "coordinator",
    "mcp": {
      "files": {"command": ["npx", "-y", "@modelcontextprotocol/server-filesystem", "/home/me/Documents"], "tools": {"write_*": false}},
      "search": {"type": "http", "url": "https://mcp.example/mcp", "headers": {"Authorization": "Bearer {env:SEARCH_TOKEN}"}}
    }
  }
  ```

  The ids `poc`, `thunderbird` and `n1` are the coordinator's and are refused even when that server is not configured. A reserved id, an invalid declaration or an `mcp` that is not an object stops the coordinator at start with the file path and the server id, never a declared value. Restart the coordinator after editing the file.
- **Permissions.** WithNav decides every call as it decides any tool (ADR 0015): the most precise written rule wins, and a written deny is final; when no rule matches, the enabled built-in `permission-default` flow judges the call (including read-only, inert and recoverable evidence) and may allow it, otherwise WithNav asks the owner. Its MCP tool descriptions explicitly describe effects: `state`, `mail_ask` and `workflow_list` read only; `mail_read` calls the model and writes local state; `workflow_propose` calls the model and creates only a pending proposal, never activating it. The bridge supplies truthful MCP `readOnlyHint` annotations; WithNav currently does not forward MCP annotations to the permission flow, so the descriptions are the available evidence. If the flow is disabled, missing or unavailable in the coordinator Service, reads keep asking.
- **Decision model (opt-in).** The flow judges through WithNav's Instinct layer, which speaks only the System One decisions API (ADR 0003); the chat model never stands in for it. Without one the flow runs, fails with `provider_error` (client `unavailable`) and falls back to the rules, so every call no rule covers asks, a read-only `listAccounts` or a bash `ls` included; the coordinator says so at start. To let the flow allow reads, point it at a System One endpoint you already use and assign it yourself: set `ASSISTANT_POC_INSTINCT_URL='http://YOUR-GATEWAY/v1/systemone'`, `ASSISTANT_POC_INSTINCT_MODEL='<decision model>'` and `ASSISTANT_POC_INSTINCT_API_KEY` next to the `ASSISTANT_POC_MODEL_*` variables (the decision model joins the catalogue written from them, as `assistant-poc-instinct/<model>` with `api` `systemone`), then add `"layers": {"instinct": "assistant-poc-instinct/<model>"}` to the coordinator's `config.json` and restart. Nothing is assigned for you, no allow rule is seeded, and a written deny still wins before the flow. An **Always** answer records its rule in the coordinator's permission store, in its data directory, not in this prototype's state file. The prototype's state file and mail config are not on WithNav's floor (its protected names are fixed); they lie outside `~/.assistant`, where any access asks.

**Open question:** Should the permission flow consider an MCP server's `readOnlyHint` and `destructiveHint` as evidence?
A server can mislabel a destructive tool as read-only, potentially biasing an automatic allow; forwarding those claims would also change WithNav's shared permission behavior.
- **Tests.** `cargo test -p assistant-poc-coordinator`: `tests/bridge.rs` runs coordinator sessions against a scripted fake model and a prototype app on a temporary state file (state read, a refused call, a task closed, a pending proposal, corrections superseding the proposal they replace, an invalid correction keeping the pending proposal, the Thunderbird filter against a fake server, transforms allowed, refused and stopped, an owner MCP server from a temporary `config.json` allowed and refused beside the bridge, Thunderbird and N1, owner declarations refused at start, read-only calls asking without a decision model, the same calls allowed by the permission flow with an opted-in fake System One endpoint, a written deny staying final with it); `tests/n1.rs` runs the real sandbox of this machine (success, no network or files, timeout, memory cap, a forked process, cancellation, oversized data) and fails where it cannot run.

## Limits and checks

- This is a best-effort recent-date snapshot, not a lossless arrival cursor. Old-dated mail, concurrent mailbox changes and messages outside the selected page can be missed. Thunderbird may refresh an IMAP folder internally while searching, even though this prototype calls only the four read tools and refuses all other tool names.
- Mail bodies larger than 256 KiB or withheld as encrypted fail the read; attachments are not saved or analysed. Text extraction can differ from the original HTML. Model classifications can be wrong; missing amount or vendor cannot create or match a task. Matching does not distinguish equal amounts in different currencies or multiple identical invoices.
- Processed mail identities are saved, so a restart does not repeat an action already taken. The same receipt can be matched only to an open task already present when processed.
- The workflow engine (validation, N0 conditions and arguments, simulated tools, run trace) lives in `crates/assistant-poc-engine` with its own tests (`cargo test -p assistant-poc-engine`); this crate keeps the HTTP server, routes, wiring and page.
- The digest tests (`cargo test -p assistant-poc digest`) use a loopback fake model that records the request, fake mails through the real classification path, a fixed clock and a temporary state file.
- The small-model tests (`cargo test -p assistant-poc-model` and `cargo test -p assistant-poc small_model`) use only the loopback fake model: answers with prose and fences, broken, partial and mistyped JSON, the repair round, a timeout, and a failed mail kept across a restart.
- Model failures and invalid structured outputs appear per mail. No real model or real mail is needed for `python3 crates/assistant-poc/tests/smoke.py`, the scripted mail smoke test `mail_smoke.py` (one-account config) and `mail_accounts_smoke.py` (two accounts, a shared message, restart, legacy and invalid config), `mail_reclassify_smoke.py` (reclassifying one mail after a restart, same local id in two folders) after building `assistant-poc`.
