# assistant

The personal assistant: a second product on the WithNav session harness (`withnav-harness`),
with its own executable, configuration, data and session composition. Mail analysis and the
default CLI session are tool-less; Shopper can optionally use public search.

The assistant keeps work items, decisions, suggestions, reminders and workflow history in a
local SQLite store, and serves an authenticated HTTP API for the web app. The fixture-mail
routine analyses mail and delivers a daily digest to a local file. Data survive a restart.
An optional Telegram bot can deliver that digest and pending decisions. Thunderbird mail uses
a bounded overlap, not a lossless arrival cursor; see the limitations below.

## What it keeps where

`--home <dir>` (or `ASSISTANT_HOME`) puts everything under one folder; without it the user's
directories are used (`~/.config/withnav-assistant`, `~/.local/share/withnav-assistant` on
Linux).

| Path | Holds |
| --- | --- |
| `config/models.json`, `config/config.json`, `config/auth.json` | The model catalogue, the `assistant` agent's model, the provider keys. The assistant's own, never WithNav's. |
| `config/assistant.json` | The routine: mailbox, digest time, outbox. |
| `config/persona-mcp.json` | Optional, owner-managed Shopper search connection. |
| `data/assistant.db` | Conversation history: one session per analysed mail. |
| `data/work.db` | The work store: admitted mail and its facts, source cursors and health, digests and their delivery. |
| `data/outbox/` (default) | Delivered digests, `daily-<YYYY-MM-DD>.md`. |

The assistant refuses to start when one of its directories equals, contains or is inside one of
WithNav's, compared both as written and after resolving symlinks in the existing part of the
path. A path containing `..`, or whose existing part cannot be resolved, is refused as
ambiguous. New directories are created `0700`. This keeps the two products' files apart; it is
not a sandbox (a bind mount, a hard link or a symlink created after the check is not detected).

## Shopper search

Opt in by creating `config/persona-mcp.json` in the assistant's config directory. Point it at
your own trusted SearXNG MCP adapter (not the SearXNG `/search` HTTP API):

```json
{"shopper":{"searxng":{"type":"http","url":"http://127.0.0.1:8080/mcp"}}}
```

The same declaration accepts the harness's stdio `command` array instead of the HTTP transport.
The file is read at startup; remove it or set `enabled` to `false` and restart to disable the
connection. Invalid declarations are rejected. The assistant's persona and mail-analysis
session services never load the legacy `config.json` `mcp` map. The Thunderbird mailbox
adapter is configured separately and does not give the model a mail tool.

Only Shopper can call `searxng_web_search`, exactly as named by the adapter. No other tool,
resource, MCP App or prompt is opened by this connection. The harness still checks ordinary
call permissions; registering this server is not blanket approval to use it. Search terms
are sent to the configured adapter. Use only a trusted endpoint or executable; a stdio MCP
program runs with the assistant user's privileges, not in an OS sandbox.

## The daily digest

`config/assistant.json`:

```json
{
  "mailbox": { "name": "fixture", "dir": "/absolute/path/to/mailbox" },
  "digest": { "at": "07:30", "time_zone": "Europe/Paris" },
  "outbox": "/absolute/path/to/outbox"
}
```

`outbox` is optional (default `data/outbox`). Use an IANA `time_zone` to follow daylight saving
time. The legacy `utc_offset` remains accepted instead, but never alongside `time_zone`.
For a spring gap the requested time moves forward by the size of the gap; for a fall fold the
earlier occurrence is used. Only the current local day's digest is composed after downtime.

The mailbox of this version is **synthetic**: a folder of `*.json` files, one message each,
which the assistant reads and never changes:

```json
{ "id": "m-0001", "received_at": "2026-12-01T06:40:00Z",
  "from": "billing@example.test", "subject": "Your invoice", "body": "..." }
```

A new message must sort after the previous ones by `(received_at, id)`, as an IMAP UID grows.

One pass (`assistant tick`) does, in order:

1. **Read** the messages after the stored cursor. The new mail, the advanced cursor and the
   source's health are written in one transaction. If the folder or any file cannot be read,
   nothing is admitted and the source is recorded as **not checked**.
   Admitted mail is also processed separately by each active, authorized invoice workflow.
   Its extraction requires a numeric loopback HTTP model and never falls back to a cloud model;
   the workflow records each observation and its effects together. A loopback server could
   still forward data elsewhere, so its deployment must prevent that.
2. **Analyse** each new mail in its own session, sent as an external observation
   (`observation:mail`), never as the owner's message, with the configured model and no tool.
   The answer must be one JSON record (`category`, a one-line `summary`, `action_needed`,
   `due`); anything else is a failed attempt, and a mail is reported as not analysed after
   three. A model that cannot be reached (none configured, provider down, timeout) does not use
   up attempts: the mail waits for the next pass.
3. **Compose** the local day's digest once its time has passed, at most once per day, from the
   analysed mail not yet in a digest. A source that was not checked is said so, never shown as
   "No new mail". Missed days after a downtime get no digest; their mail goes into the next one.
4. **Deliver** every composed, undelivered digest to the outbox, then record the delivery.

### Commands

```sh
assistant --home <dir> tick [--now 2026-12-01T08:05:00Z] [--model <alias>] [--timeout-secs 300]
assistant --home <dir> serve [--listen 127.0.0.1:8711] [--public-origin https://assistant.example]
assistant --home <dir> pair [--url http://127.0.0.1:8711] [--revoke-all]
assistant --home <fresh-dir> seed-demo
assistant --home <fresh-dir> seed <demo|worst-case|empty>
assistant --home <dir> status
assistant --home <dir> health
assistant --home <dir> ask "<question>"
assistant --home <dir> probe-mail
assistant telegram-whoami
```

- `tick` runs one pass and prints a JSON report. `--now` sets the clock of the pass, to replay
  or demonstrate several days in a few seconds.
- `serve` requires `ASSISTANT_TOKEN` (the read-only bearer, at least 32 visible ASCII
  characters) and serves the web app and the engine API on `data/engine.db`, creating or
  upgrading it, until Ctrl-C or SIGTERM. It does not read or create `work.db`. See
  [`API.md`](API.md) for the routes, their classes and the wire contract.
- `pair` prints a single-use link (`<url>/#pair=<code>`, five minutes) that pairs the browser
  opening it; `--revoke-all` signs out every browser. It needs a home `serve` already created.
- `seed-demo` writes three demonstration tasks and one pending card (labelled `démo`) into the
  engine of an explicit `--home`. An empty home becomes a demo home (`data/demo-home`); a home
  holding anything else without that marker is refused, and the engine checks the marker again
  before writing. Running it again adds nothing. It is refused while `serve` runs on that home:
  the engine holds `data/engine.db.lock` for as long as it is open, so a second `serve` on the
  same home is refused too.
- The proof-of-concept digest and invoice loop with its `/v1/` API now runs only under the hidden
  `legacy-serve` command (`--interval-secs`, `--ticks`, `--model`), until the engine replaces it.
- `seed` creates a local fixture in a fresh, explicit `--home`; it refuses existing data.
- `status` prints the work store: each source's health and cursor, mail by status, digests and
  where they were delivered. It also shows Telegram health and queued instructions.

The model is the one `config.json` assigns to the `assistant` agent, or `--model`. Invoice
extraction requires a loopback endpoint; the separate digest analysis does not enforce that
restriction. Point its model at a local endpoint to keep its mail analysis on the machine.

For invoice tracking, configure both a local chat model and a local SystemOne-compatible
Instinct endpoint in the assistant's own `config/models.json`:

```json
{
  "providers": {
    "local": {"base_url": "http://127.0.0.1:8080/v1", "api_key_env": "ASSISTANT_LOCAL_KEY"},
    "instinct": {"base_url": "http://127.0.0.1:8081/v1", "api_key_env": "ASSISTANT_INSTINCT_KEY"}
  },
  "models": {
    "local/chat": {"provider": "local", "model": "chat", "context_window": 32768, "supports_tools": true},
    "instinct/judge": {"provider": "instinct", "model": "judge", "api": "systemone"}
  }
}
```

Assign them in `config/config.json`:

```json
{"default_agent":"assistant", "agents":{"assistant":{"model":"local/chat"}},
 "layers":{"instinct":"instinct/judge"}}
```

Set both named environment variables for the service to the keys expected by the local servers
(if they require no key, use a non-secret placeholder). Instinct is called at
`http://127.0.0.1:8081/v1/systemone`; it is not an OpenAI chat-completions endpoint. Invoice
extraction and Instinct require numeric loopback HTTP endpoints, no custom headers, and no
fallback. A local forwarding proxy can still send mail elsewhere; operate trusted services.

### Demonstration

Scripted, with no model and no network beyond localhost (each `tick` is a separate process,
so every step is also a restart):

```sh
cargo test -p assistant --test digest
```

It runs two mails through a scripted model, then checks: one digest on the due day and none
again the same day; a lost cursor re-reads the mailbox and admits or analyses nothing twice; a
lost delivery record rewrites the same file, no second digest; a later mail goes into the next
day's digest; an unreadable mailbox gives a digest saying "NOT CHECKED"; an unusable answer is
retried three times, then reported; `legacy-serve` does the due work unattended.

By hand, with a local OpenAI-compatible server on `http://127.0.0.1:8080/v1` serving a model
named `local` (llama.cpp's `llama-server`, for one):

```sh
H=/tmp/assistant-demo
mkdir -p $H/config $H/mailbox
cat > $H/config/models.json <<'JSON'
{"providers": {"local": {"base_url": "http://127.0.0.1:8080/v1", "api_key_env": "ASSISTANT_DEMO_NO_KEY",
                         "headers": {}}},
 "models": {"local/local": {"provider": "local", "model": "local", "context_window": 32768,
                            "supports_tools": true}}}
JSON
echo '{"default_agent": "assistant", "agents": {"assistant": {"model": "local/local"}}}' \
  > $H/config/config.json
cat > $H/config/assistant.json <<JSON
{"mailbox": {"name": "fixture", "dir": "$H/mailbox"},
 "digest": {"at": "08:00", "utc_offset": "+00:00"}}
JSON
echo '{"id": "m-1", "received_at": "2026-12-01T06:40:00Z", "from": "billing@example.test",
  "subject": "Invoice 42 EUR", "body": "Your power bill of 42 EUR is due on 2026-12-15."}' \
  > $H/mailbox/m-1.json
ASSISTANT_DEMO_NO_KEY=local assistant --home $H tick --now 2026-12-01T07:00:00Z  # analysed, not due
ASSISTANT_DEMO_NO_KEY=local assistant --home $H tick --now 2026-12-01T08:05:00Z  # digest delivered
cat $H/data/outbox/daily-2026-12-01.md
assistant --home $H status
```

The key comes from the variable `api_key_env` names (any value for a local server that checks
none); check that no cloud key is set in the environment the binary runs in.

Invoice extraction accepts an explicit UTC timestamp or a date-only deadline. A date-only
deadline is interpreted at local midnight in the configured `digest.time_zone` (or the legacy
fixed offset). If midnight is skipped or repeated, the earlier occurrence is selected and a
gap moves forward by its size. Reminder leads are elapsed durations, not calendar days. Date
normalization is model output: an unknown year must not be invented, and malformed dates are
rejected rather than scheduled.

The invoice classification uses fixed Instinct score thresholds: below 0.2 is recorded as
not a bill, 0.2–below 0.8 asks the owner, and 0.8 or above proposes a bill. These scores are
not calibrated probabilities. When classification and extraction disagree, the mail remains
pending; an unavailable Instinct is retried rather than treated as a negative. A review with
missing extracted details cannot create a bill automatically.

## Use it from a browser

With `assistant serve` running, run `assistant pair` on the server (use the same `--home`, if
set). Open the printed link within five minutes. It works once and signs the browser in without
giving it `ASSISTANT_TOKEN`. Use `assistant pair --revoke-all` to sign every browser out.

For a phone, bind `serve --listen <tailscale-ip>:8711` and run
`assistant pair --url http://<tailscale-ip>:8711`. Do not expose the HTTP listener on an untrusted
network or share its host name with untrusted apps. See [Browser sessions](API.md#browser-sessions)
for the remote-access and cookie rules.

## Telegram setup

1. Use BotFather to create a bot. Enable topics on a private supergroup, add the bot and give it
   the permissions required to read and send messages. Disable bot privacy mode for ordinary group
   text; Telegram's group delivery rules still apply. Keep the bot token secret.
2. Stop the assistant's Telegram worker, send a message in General and in each desired topic, then
   run `ASSISTANT_TELEGRAM_BOT_TOKEN=... assistant telegram-whoami`. It prints the bot, sender,
   chat and topic IDs from pending updates without acknowledging them. General may have no topic
   ID; it maps to the Coordinator. Treat these IDs as private.
3. Add the following to `config/assistant.json`, alongside `mailbox` and `digest`:

    ```json
    "telegram": {
     "owner_id": 123456,
     "group_id": -1001234567890,
     "topics": { "42": "budget", "43": "ops", "44": "shopper" }
    }
    ```

    This is a property of the enclosing JSON object, for example:

    ```json
    {
      "mailbox": {"name":"family", "thunderbird":{"account_id":"ACCOUNT_ID", "folder_path":"FOLDER_PATH", "mcp":{"type":"http", "url":"http://HOST:PORT/mcp"}}},
      "digest": {"at":"07:30", "time_zone":"Europe/Paris"},
      "telegram": {"owner_id":123456, "group_id":-1001234567890, "topics":{"42":"budget", "43":"ops", "44":"shopper"}}
    }
    ```

4. Set `ASSISTANT_TELEGRAM_BOT_TOKEN` in the assistant service's environment and start `legacy-serve`.
   `tick` performs one non-blocking poll. No token or no Telegram configuration disables the
   gateway; `health` and `status` report `disabled`.

The optional top-level `telegram_api_base` in `assistant.json` can point to a numeric-loopback
HTTP Bot API server, for example `http://127.0.0.1:9000`. Omit it for Telegram's official API.
Tokens are sent to that endpoint: use only a local server you trust.

Decisions go only to their mapped persona's topic, with General reserved for the Coordinator.
The first valid answer on the web or Telegram wins; a resolved or withdrawn card is edited in
place. Accepted owner text is an authenticated instruction: General goes to the Coordinator
(the same conversation as the web app's Ask), a mapped topic to its persona, and the answer is
queued for the same topic. A message in an unmapped topic, or longer than 8000 characters, gets
a short notice instead. The exact owner message `paid` in Budget (or web Ask) marks the
one open tracked Budget bill paid; when more than one is open, Budget asks which bill.
This records the owner's statement and does not make a payment. See [Personas](#personas). Telegram retains
updates for at most 24 hours; `gap_at` warns when a long interruption may have lost updates.
Delivery retries definite failures; an uncertain send is recorded as ambiguous and is not
automatically resent. Fired reminders are reconciled to their item's mapped persona topic using
a stable key, including after a restart between firing and enqueueing. An overdue reminder is
labelled late. Health reports unmapped personas and Telegram-rejected chats or topics as
repair-needed; it does not reroute them to General. Decision messages that exceed Telegram's
limit say they are shortened and point to the full details in the web app. There is no
exactly-once guarantee or automatic ambiguous-send repair.
Before delivering queued notifications the worker attempts to drain and admit pending Telegram
updates. If that check fails, is rate-limited or exceeds its bounded pass, delivery waits until
the next successful check. A payment arriving after the check or after a send starts can still race
the reminder; Telegram does not provide an atomic transaction with the local work store.
Rejected chat/topic deliveries stay failed until a caller confirms repair and invokes the
`retry_repaired_target` gateway method; no CLI or web repair action is available yet. Old
repair entries do not clear automatically when a target is changed.

## Personas

The Coordinator, Budget, Ops and Shopper each run in their own session service, over their own
conversation database `data/personas/<persona>.db`, with their own contract and tool ceiling.
The Coordinator can use `skill`, which loads instructions and changes nothing: its
working folder `data/personas/coordinator` holds the `workflow-authoring` skill embedded in the
binary, rewritten at each start and validated for that exact content (`assistant` records the
validation in `data/withnav.db`; revoking it keeps it revoked). The start is refused if that
folder holds anything more, or if `skills.paths` in `config.json` or a surrounding git
checkout would offer the Coordinator another skill. Budget, Ops and Shopper see no skill.
Shopper can also use the optional search tool described above; Budget and Ops have no tools.

What is per persona and what is not: the harness gives one service one composition (contract,
tool ceiling, agent roster) and one MCP manager for all its sessions, so each persona is its own
service; there is no per-session composition. A persona service starts only the MCP servers
`config/persona-mcp.json` declares for it (today the Shopper's `searxng`, offering only
`searxng_web_search`), never `config.json`'s `mcp`. The rest is shared: `config.json` (model
assignments, `default_agent`, which each roster names as an alias of the persona's own agent),
`data/withnav.db` (permission rules and skill validations), secrets and memory under `data/`. Each keeps one conversation, continued across restarts. A persona uses the model
`config.json` assigns to its agent (`coordinator`, `budget`, `ops`, `shopper`), else the
`assistant` agent's; `--model` overrides both.

`serve` answers queued owner messages as they arrive; `tick` answers the due ones once. A
permission question can only wait while `serve` runs: its session lives in that process. A
`tick` that raises one withdraws it before exiting and tells the owner the call did not run; a
`tick` with nothing due still settles what a stopped `serve` left, unless a `serve` is running. One
process per home answers them (`data/work.db.ask.lock`). An owner message is admitted and
answered once: admission is keyed by its channel identity, and the answer, its Telegram reply
and the completion commit together. Tool calls are not exactly once: a turn runs outside any
transaction. A durable mark is written before each turn and before each permission answer is
passed on. After a crash, a turn of a persona with no tool a rerun could repeat (today: none
but the MCP-enabled Shopper; the Coordinator's skill loader changes nothing) is asked again;
any other is not rerun, and the owner is told whether the call ran, did not, or is unknown. A Telegram send whose outcome is
unknown is recorded as ambiguous and not repeated, so a reply can be missing, never doubled.

A tool call that needs the owner's permission (an unvalidated skill, a Shopper search) is
asked as one decision, `Allow once` or `Deny`, in the web app and the persona's topic; the same
conversation resumes on the answer, and that persona's other messages wait meanwhile. A restart
withdraws an unanswered question; see [API.md](API.md#ask-and-persona-conversations) for what the
owner is told in each case.

When an action outside a persona's tools is needed, it can raise a decision for the owner, shown
with the other decisions on the web and in the persona's topic. Approving that decision records it;
the owner does the action. A permitted Shopper search can run after the harness authorizes it.

## Thunderbird capability probe

Replace the fixture `mailbox` in `config/assistant.json` with a Thunderbird declaration:

```json
{
  "mailbox": {
    "name": "thunderbird",
    "thunderbird": {
      "account_id": "ACCOUNT_ID",
      "folder_path": "FOLDER_PATH",
      "overlap_days": 3,
      "mcp": { "type": "http", "url": "http://HOST:PORT/mcp" }
    }
  },
  "digest": { "at": "07:30", "utc_offset": "+01:00" }
}
```

The harness also accepts stdio declarations, for example `"mcp": {"command": ["program",
"arg"]}`. For an HTTP server requiring authentication, set a header with an environment
reference, for example `"headers": {"Authorization": "Bearer {env:THUNDERBIRD_TOKEN}"}`;
never put the credential in the URL. Run `assistant --home <dir> probe-mail`: it lists advertised
tool names, account IDs and folder paths and checks the configured scope without fetching message
bodies. Its output contains private identifiers.

One account and folder are supported per configuration. `overlap_days` is optional (default 3,
range 1–90): the first scan begins that many days before now; subsequent scans begin that many
days before the last successfully committed check. Each pass checks folder refresh, enumeration
and counts; a failed or inconsistent check is `unchecked`, not an empty mailbox. On the first
successful scan, the reader records the number of older messages without fetching them. Later
decreases in that count are accepted as departures; unexplained increases are reported as
`unchecked` because they may be backdated arrivals. More than 1,000 messages in one window is
rejected rather than partially imported. Duplicate message identities in the same folder likewise
leave the source unchecked.
An older Date header can fall outside the window, and a move during a pass can shift offset
pages. Count reconciliation catches such gaps only when the resulting counts differ; equal
counts are not proof of completeness: an arrival and a departure in the old region during the
same pass can cancel out and go undetected. For a later improvement, contribute an incremental
“messages since native key” tool to [Thunderbird MCP](https://github.com/TKasperczyk/thunderbird-mcp)
and replace the date window with the verified native cursor.

## Limits of this version

- Thunderbird's bounded window can miss old-dated or concurrently moved messages even when
  counts match; it is not a lossless arrival cursor.
- Local file delivery is idempotent by file name. Telegram tracks ambiguous sends separately;
  nothing here claims remote exactly-once delivery.
- The mail body is kept in `work.db` and in the analysis session's history, with no retention
  policy yet.
- One mailbox and one daily digest routine. The invoice workflow engine is
  deliberately fixed: it does not execute arbitrary workflow steps or pay a bill.
- The `paid` shortcut recognizes only that exact English word, not arbitrary payment instructions.
  A web Ask message is not mirrored to Telegram General, nor a Telegram reply quoted against the
  owner's message.

## Editing an invoice workflow

On a new home, initialize the fixed invoice workflow before editing it. An authenticated
`GET /v1/workflows/invoice-setup` previews the exact version permissions and Budget's standing
mandate; send the returned proposal and both permission lists in an authenticated `POST` to the
same path to approve them. This also makes all previously admitted mail eligible for processing.
See [Invoice workflow authoring](API.md#invoice-workflow-authoring). There is no setup screen yet.

In Studio, open an active invoice workflow and try “Remind me two days earlier”. Confirm that
it applies to new invoices, inspect the TOML diff and replay results, then activate. Existing
bills and reminders are not rescheduled. Revert restores the previous version for future runs;
it does not undo effects or change the version of any existing run. A draft that adds local
permissions requires an explicit owner grant and can never change the persona's standing mandate.
Legacy preview-only workflow records are not editable.

The web authoring assistant recognises only invoice reminder timing requests, not general natural
language workflows. A host can separately register `workflow::edit_tools::draft_tool` in a trusted
owner-authoring conversation, bound to a specific workflow. That tool records a draft for owner
review; it cannot activate, grant permissions, or revert. Do not expose it to mail extraction or
any other session processing external observations. See [Invoice workflow authoring](API.md#invoice-workflow-authoring).
