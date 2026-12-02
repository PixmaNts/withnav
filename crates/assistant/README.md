# assistant

The personal assistant: a second product on the WithNav session harness (`withnav-harness`),
with its own executable, configuration, data and session composition. Its model has no tool:
it answers in text.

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
| `data/assistant.db` | Conversation history: one session per analysed mail. |
| `data/work.db` | The work store: admitted mail and its facts, source cursors and health, digests and their delivery. |
| `data/outbox/` (default) | Delivered digests, `daily-<YYYY-MM-DD>.md`. |

The assistant refuses to start when one of its directories equals, contains or is inside one of
WithNav's, compared both as written and after resolving symlinks in the existing part of the
path. A path containing `..`, or whose existing part cannot be resolved, is refused as
ambiguous. New directories are created `0700`. This keeps the two products' files apart; it is
not a sandbox (a bind mount, a hard link or a symlink created after the check is not detected).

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
assistant --home <dir> serve [--listen 127.0.0.1:8711] [--interval-secs 60] [--ticks <n>] [--model <alias>]
assistant --home <fresh-dir> seed <demo|worst-case|empty>
assistant --home <dir> status
assistant --home <dir> health
assistant --home <dir> ask "<question>"
assistant --home <dir> probe-mail
assistant telegram-whoami
```

- `tick` runs one pass and prints a JSON report. `--now` sets the clock of the pass, to replay
  or demonstrate several days in a few seconds.
- `serve` requires `ASSISTANT_TOKEN` and serves the HTTP API alongside periodic passes, until
  Ctrl-C (or `--ticks` passes). See [`API.md`](API.md) for authentication and the wire contract.
- `seed` creates a local fixture in a fresh, explicit `--home`; it refuses existing data.
- `status` prints the work store: each source's health and cursor, mail by status, digests and
  where they were delivered. It also shows Telegram health and queued instructions.

The model is the one `config.json` assigns to the `assistant` agent, or `--model`. Invoice
extraction requires a loopback endpoint; the separate digest analysis does not enforce that
restriction. Point its model at a local endpoint to keep its mail analysis on the machine.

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
retried three times, then reported; `serve` does the due work unattended.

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

4. Set `ASSISTANT_TELEGRAM_BOT_TOKEN` in the assistant service's environment and start `serve`.
   `tick` performs one non-blocking poll. No token or no Telegram configuration disables the
   gateway; `health` and `status` report `disabled`.

Decisions go only to their mapped persona's topic, with General reserved for the Coordinator.
The first valid answer on the web or Telegram wins; a resolved or withdrawn card is edited in
place. The gateway saves accepted owner text as an authenticated instruction, **but does not
yet dispatch it to a persona**. The queued count is visible in CLI health. Telegram retains
updates for at most 24 hours; `gap_at` warns when a long interruption may have lost updates.
Delivery retries definite failures; an uncertain send is recorded as ambiguous and is not
automatically resent. Fired reminders are reconciled to their item's mapped persona topic using
a stable key, including after a restart between firing and enqueueing. An overdue reminder is
labelled late. Health reports unmapped personas and Telegram-rejected chats or topics as
repair-needed; it does not reroute them to General. Decision messages that exceed Telegram's
limit say they are shortened and point to the full details in the web app. There is no
exactly-once guarantee or automatic ambiguous-send repair.
Rejected chat/topic deliveries stay failed until a caller confirms repair and invokes the
`retry_repaired_target` gateway method; no CLI or web repair action is available yet. Old
repair entries do not clear automatically when a target is changed.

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
- One mailbox and one daily routine. Admitted mail reaches authorized invoice workflows in the
  periodic pass. Telegram owner instructions are queued but not yet acted on.
