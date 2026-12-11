# assistant

The personal assistant: a second product on the WithNav session harness (`withnav-harness`),
with its own executable, configuration, data and session composition.

`assistant serve` is the engine host: it serves the web app and the owner's API over
`data/engine.db` (tasks, cards, workflows, runs), owned by `assistant-engine`. Browsers pair from
the command line; scripts read with a bearer token. The proof-of-concept loop (daily mail digest,
invoice workflow, `work.db`, its `/v1/` API and Telegram delivery) is gone: the engine replaces it.

## What it keeps where

`--home <dir>` (or `ASSISTANT_HOME`) puts everything under one folder; without it the user's
directories are used (`~/.config/withnav-assistant`, `~/.local/share/withnav-assistant` on
Linux).

| Path | Holds |
| --- | --- |
| `config/models.json`, `config/config.json`, `config/auth.json` | The model catalogue, the `assistant` agent's model, the provider keys. The assistant's own, never WithNav's. |
| `config/persona-mcp.json` | Optional, owner-managed HTTP connections to the MCP servers personas are granted. |
| `data/engine.db` | The engine: definitions, events, runs, tasks, cards. Upgraded in place with a `engine.db.pre-migration-<from>-to-<to>.db` backup. |
| `data/engine.db.lock` | Held by the process that has `engine.db` open; a second one is refused. |
| `data/browser.db` | Paired browser sessions and pending pairing codes, hashed. |
| `data/demo-home` | Present only in a home `seed-demo` made for demonstration data. |
| `data/assistant.db` | Conversation history of `ask`. |

The assistant refuses to start when one of its directories equals, contains or is inside one of
WithNav's, compared both as written and after resolving symlinks in the existing part of the
path. A path containing `..`, or whose existing part cannot be resolved, is refused as
ambiguous. New directories are created `0700`. This keeps the two products' files apart; it is
not a sandbox (a bind mount, a hard link or a symlink created after the check is not detected).

## Commands

```sh
assistant --home <dir> serve [--listen 127.0.0.1:8711] [--public-origin https://assistant.example]
assistant --home <dir> pair [--url http://127.0.0.1:8711] [--revoke-all]
assistant --home <fresh-dir> seed-demo
assistant --home <dir> health
assistant --home <dir> ask "<question>" [--model <alias>] [--timeout-secs 600]
```

- `serve` requires `ASSISTANT_TOKEN` (the read-only bearer, at least 32 visible ASCII
  characters) and serves the web app and the engine API on `data/engine.db`, creating or
  upgrading it, until Ctrl-C or SIGTERM. At start it runs the demonstration runs a previous
  server left queued or whose claim expired (there is no scheduler). See [`API.md`](API.md) for the routes, their classes
  and the wire contract.
- `pair` prints a single-use link (`<url>/#pair=<code>`, five minutes) that pairs the browser
  opening it; `--revoke-all` signs out every browser. It needs a home `serve` already created.
- `seed-demo` writes three demonstration tasks (labelled `démo`) into the
  engine of an explicit `--home`, installs two demonstration workflows (`demo-releve-matin`,
  `demo-releve-weekend`) subscribed to the `demo.reading@1` event kind, admits one demonstration
  reading and runs it through both, each run to its declared output. It also installs the
  synthetic `demo.invoice@1` kind: once the owner activates a workflow subscribed to it, each
  sample invoice sent from the Workflows screen (`POST /api/v1/demo/invoices`) runs it, and a
  `task` step gives one owner task per invoice. It prints what it added as
  JSON (`tasks_created`, `workflows_created`, `events_admitted`,
  `runs_finished`). An empty home becomes a demo home (`data/demo-home`); a home
  holding anything else without that marker is refused, and the engine checks the marker again
  before writing. Running it again adds nothing. It is refused while `serve` runs on that home:
  the engine holds `data/engine.db.lock` for as long as it is open, so a second `serve` on the
  same home is refused too.
- `health` starts the session service, prints where it keeps its data, and stops.
- `ask` asks one question in a new session with the model `config.json` assigns to the
  `assistant` agent, or `--model`, and prints the answer.

## Use it from a browser

```sh
assistant --home ~/demo-assistant seed-demo            # optional: demonstration data
ASSISTANT_TOKEN=<32+ visible characters> assistant --home ~/demo-assistant serve
assistant --home ~/demo-assistant pair --url http://127.0.0.1:8711
```

Open the printed link within five minutes. It works once and signs the browser in without
giving it `ASSISTANT_TOKEN`; the page removes the code from the address bar. Today, Tasks and
Workflows read the engine, and Tasks says who created each task and can mark an open one done
(Terminer): Workflows shows each workflow's sentence and graph from its active
version, and opens its own run history (path, outputs, effects). Mails and Conversation say they
are not wired to the engine yet. The Conversation tab talks to one persona at a time, the
Coordinator by default: the persona picker beside New conversation switches to another
persona's own list (list, new, resume, send, stream, model and skill choice; see `API.md`), and
Tools shows what that persona is granted. Only a persona's own root conversations exist under
it: another persona's, one in another workspace, and the child conversations of delegated
tasks, answer `404` and are not listed. nav web shows children under their parent; the
assistant hides them on purpose until it has a read-only view for them.

For a phone, bind `serve --listen <tailscale-ip>:8711` and run
`assistant pair --url http://<tailscale-ip>:8711`. Behind a trusted HTTPS proxy pass
`--public-origin https://<name>`: the session cookie is then `Secure`. Do not expose the HTTP
listener on an untrusted network or share its host name with untrusted apps.

## Persona tools

Each persona's tools are seeded in the binary (`personas.rs`): the Coordinator may use `skill`,
read the engine (`tasks_read`, `workflows_read`, `runs_read`, `cards_read`), create a task
(`task_create`, recorded as created by the Coordinator) and propose a new workflow
(`workflow_propose`, which only stores a version and a card the owner answers in Aujourd'hui),
both writes in the owner's conversations only; the
Shopper may call `searxng_web_search` of the `searxng` MCP server, and no other tool of it;
Budget, Ops and mail extraction have none. Nothing else can grant a tool.

`config/persona-mcp.json` only says how to reach the servers those grants name, over HTTP:

```json
{"searxng":{"type":"http","url":"http://127.0.0.1:8080/mcp"}}
```

Point it at your own trusted SearXNG MCP adapter (not the SearXNG `/search` HTTP API). A
declaration holds only `type` (`"http"`), `url`, `enabled`, `startup_timeout_ms` and
`call_timeout_ms`: a `command` (no program is ever started), `headers` (no credential in this
file), a URL with a user, or any other field refuses the start, naming the server and never a
value. A server nobody is granted is never contacted; a granted server the file does not
declare is granted but unavailable. The file is read at startup; remove the entry or set
`enabled` to `false` and restart to disable it. `config.json`'s `mcp` map is never started.
The Thunderbird mailbox adapter is configured separately and does not give the model a mail
tool.

No resource, MCP App or prompt is opened by a connection. The harness still checks ordinary
call permissions: in a conversation the owner answers a permission card, as in nav. Search
terms are sent to the configured adapter.

## Personas

The Coordinator, Budget, Ops and Shopper each run in their own session service, over their own
conversation database `data/personas/<persona>.db`, with their own contract and tool ceiling.
The Coordinator can use `skill`, which loads instructions and changes nothing: its
working folder `data/personas/coordinator` holds the `workflow-authoring` skill embedded in the
binary, rewritten at each start and validated for that exact content (`assistant` records the
validation in `data/withnav.db`; revoking it keeps it revoked). The start is refused if that
folder holds anything more, or if `skills.paths` in `config.json` or a surrounding git
checkout would offer the Coordinator another skill. Budget, Ops and Shopper see no skill.
Shopper can also use the search tool described above; Budget and Ops have no tools. Every
engine tool call passes the permission flow: a read it does not find read-only, or a write
(task creation, workflow proposal) it does not find requested, waits on the owner's permission
card in the conversation. That card allows a write once only: it offers no Always, and the
server refuses Always (which would store a rule) as well as the folder and session-configuration
answers (one approval in the harness, but named for a wider scope), so every later write the
flow does not allow asks again.
Allowing a workflow proposal never activates it: only the owner's Activer on its card in
Aujourd'hui does (`POST /api/v1/cards/{id}/answer`), and an activated workflow runs nothing
automatically yet.

What is per persona and what is not: the harness gives one service one composition (contract,
tool ceiling, agent roster) and one MCP manager for all its sessions, so each persona is its own
service; there is no per-session composition. A persona service starts only the declared MCP servers its grants
name (today the Shopper's `searxng`, offering only `searxng_web_search`), never
`config.json`'s `mcp`. The rest is shared: `config.json` (model
assignments, `default_agent`, which each roster names as an alias of the persona's own agent),
`data/withnav.db` (permission rules and skill validations), secrets and memory under `data/`. Each keeps one conversation, continued across restarts. A persona uses the model
`config.json` assigns to its agent (`coordinator`, `budget`, `ops`, `shopper`), else the
`assistant` agent's.

The owner's words reach a persona through the web host's conversations only: the work.db
message queue, its web Ask and its Telegram topics were removed with the proof-of-concept loop.

## Mail connectors

`mail` reads one Thunderbird account and folder over its MCP server (or a fixture folder of
`*.json` messages), never changing the mailbox. Only the prototype server uses it today; the engine's mail input
will. Its limits:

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
