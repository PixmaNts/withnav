# Bosco

Bosco, the personal assistant: a second product on the WithNav session harness (`withnav-harness`),
with its own executable, `bosco`, configuration, data and session composition. The crates keep the
name they were written under, `assistant`.

`bosco serve` is the engine host: it serves the web app and the owner's API over
`data/engine.db` (tasks, cards, workflows, runs), owned by `assistant-engine`. Browsers pair from
the command line; scripts read with a bearer token. The proof-of-concept loop (daily mail digest,
invoice workflow, `work.db`, its `/v1/` API and Telegram delivery) is gone: the engine replaces it.

## What it keeps where

`--home <dir>` (or `BOSCO_HOME`) puts everything under one folder (`config/`, `data/`,
`personas/`); without it the user's directories are used (`~/.config/bosco/config`,
`~/.local/share/bosco` on Linux), and the personas work in `~/.bosco/<persona>`. `~/.config/bosco`
itself holds the service's variables and credentials and the vault's key, whatever the home: backups
copy the configuration whole, so the key is beside it and never in it.

| Path | Holds |
| --- | --- |
| `config/models.json`, `config/config.json`, `config/auth.json` | The model catalogue, the role assignments, the provider keys. Written by the Administration screen (stored in `engine.db`) and read by every session; Bosco's own, never WithNav's. |
| `config/bosco.json` | Optional, strict: `{"personas_dir": "<absolute>", "persona_roots": "<absolute>"}`, either field optional, moves the persona definitions and the folder holding the personas' roots. The page also writes `timezone`, `auto_tasks`, `backups`, `memory` and `public_access` there. `"authentication": "off-anyone-can-take-control"`, written by hand only, turns authentication off (see Turn authentication off). |
| `config/secrets.vault` | The encrypted vault of the owner's named secrets (mode 0600, written atomically); its key is delivered separately and never stored in the home. |
| `config/personas/<persona>.md` | One definition per conversational persona (`coordinator`, `budget`, `ops`, `shopper`); see Personas. Written from the built-ins when absent, never overwritten. |
| `config/personas/<persona>/.agents/skills/` | The persona's shipped skills (the Coordinator's five; `python` and `remote-machine` with `bash`), rewritten at each start. |
| `personas/<persona>/` (`~/.bosco/<persona>/` by default) | The persona's working root, its sessions' workspace. Created `0700` when missing; an existing folder keeps its permissions. |
| `config/telegram.json` | Optional: opts the owner's Telegram places in (private chat with the Coordinator, forum topics with their personas) and the failure notifications (see Telegram). |
| `data/telegram-state.json` | The Telegram channel's next update, active thread of each place and announced failures; never the bot token. |
| `config/acp-agents.json` | Optional: the outside ACP agents the owner declares (command, folder, variables by reference), written from Administration › Agents extérieurs. |
| `config/acp-failed-tries.json` | The latest failed tries of those agents, redacted, for their cards. Only a record: it may be removed. |
| `config/persona-mcp.json` | Optional, owner-managed connections to the MCP servers personas are granted: plain HTTP, or opted into WithNav's stdio and authenticated HTTP transports. |
| `data/engine.db` | The engine: definitions, events, runs, tasks, cards. Upgraded in place with a `engine.db.pre-migration-<from>-to-<to>.db` backup. |
| `data/engine.db.lock` | Held by the process that has `engine.db` open; a second one is refused. |
| `data/browser.db` | Paired browser sessions and pending pairing codes, hashed; a short name, the last use of each browser and how it was opened; while the password is on, the owner's e-mail and the Argon2id hash of the password; while an identity provider is set, its address, the client identifier and the owner's `sub` there. |
| `data/demo-home` | Present only in a home `seed-demo` made for demonstration data. |
| `data/assistant.db` | Conversation history of `ask`. |
| `data/personas/<persona>.db` | The persona's conversations. |

Bosco refuses to start when one of its directories equals, contains or is inside one of
WithNav's, compared both as written and after resolving symlinks in the existing part of the
path. A path containing `..`, or whose existing part cannot be resolved, is refused as
ambiguous. New directories are created `0700`. This keeps the two products' files apart; it is
not a sandbox (a bind mount, a hard link or a symlink created after the check is not detected).

## Commands

```sh
bosco --home <dir> serve [--listen 127.0.0.1:8711] [--public-origin https://bosco.example]
      [--trusted-proxy <address or CIDR>]... [--dangerously-disable-authentication]
bosco --home <dir> pair [--url http://127.0.0.1:8711] [--revoke-all]
bosco --home <fresh-dir> seed-demo
bosco --home <dir> health
bosco --home <dir> backup <new-dir>
bosco restore <backup-dir> --home <new-empty-home>
bosco --home <dir> vault init
bosco --home <dir> vault status
bosco --home <dir> install-service [--listen 127.0.0.1:8711] [--public-origin https://bosco.example]
      [--trusted-proxy <address or CIDR>]... [--from-settings] [--force]
bosco --home <dir> ask "<question>" [--model <alias>] [--timeout-secs 600]
```

- `serve` requires the read-only bearer token (at least 32 visible ASCII characters) from the
  systemd credential `host-token` or, when that credential is absent, from `BOSCO_TOKEN`;
  the credential wins. It serves the web app and the engine API on `data/engine.db`, creating or
  upgrading it, until Ctrl-C or SIGTERM. For `serve` only, before the runtime starts, each
  provider key delivered as a systemd credential named by a provider's `api_key_env` is placed
  in the process environment, overriding any value already there. It recovers unfinished runs at
  startup and wakes approved clock workflows while it serves. `--public-origin` and
  `--trusted-proxy` are described in [Behind a proxy](#behind-a-proxy). See [`API.md`](API.md) for the
  routes, their classes and the wire contract. `--dangerously-disable-authentication` gives
  Bosco to whoever reaches it, for that run (see Turn authentication off).
- `pair` prints a single-use link (`<url>/#pair=<code>`, five minutes) that pairs the browser
  opening it; `--revoke-all` signs out every browser. Once one browser is paired, Administration ›
  Appareils does the same for the others. It needs a home `serve` already created. For ten minutes, a
  browser opened by this link may replace a forgotten password once without the current one;
  `--revoke-all` keeps the password and the linked identity.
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
- `health` prints, without starting the server or the personas (the engine database is opened
  read-only, and immutable when the host is stopped, so it creates nothing), the version and data directories, the engine schema, a bounded `quick_check`, a
  migration marker if one was left, and counts: pending decisions, unresolved unknown-outcome
  incidents, runs that do not move, disabled workflows, the last cron admission, the last automatic backup, Telegram's state,
  and the secrets vault's state (`unlocked`, `locked:key_missing` or `locked:key_wrong`; an invalid
  key configuration is reported with a message naming its path), never a secret value or key
  material. `authentication` is `off` when the file turns it off or a running host has it off; the
  warning is then printed too, on stderr. It exits non-zero on a migration marker or a failed check. The same facts, counts
  only, are at `GET /api/v1/health/detail` (bearer or owner); `GET /api/v1/health` stays a bare
  liveness probe.
- `vault init` creates a private 32-byte key file (`BOSCO_VAULT_KEY_FILE`, or the user's
  `~/.config/bosco/vault.key`; parent directory 0700, file 0600, never overwriting)
  and an empty vault, or migrates `config/secrets.json` into it; it refuses a home that already
  has a vault. `vault status` prints the vault state and where its key is looked for, never a
  value.
- `backup <new-dir>` writes a consistent copy of the home into a new directory (refused if it
  exists; every directory 0700 and every file 0600, or 0700 when its owner may run it): every SQLite
  database, wherever it lives in the home (recognised by its header, persona folders included),
  with `VACUUM INTO` and never its `-wal`/`-shm` files, the
  config (secrets and `auth.json` included), the Telegram state, the workspace and the persona
  folders, and a `manifest.json` with each file's size and sha256 and the engine schema. It works
  while `serve` runs, but it is then not one snapshot of the whole home: each database is
  consistent on its own, copied one after the other, and a JSON state file (the Telegram offset, for
  example) may miss its last seconds. For one instant of the whole home, stop the host before
  backing up. Locks, migration markers and pre-migration copies are left out. The
  encrypted vault `config/secrets.vault` travels in the backup; the vault key file never does (a
  key file is skipped even if one was misplaced in the home). **A backup holds the provider keys in
  clear** (`config/auth.json`), and a `secrets.json` not moved into the vault yet: it is as private
  as the home. Whoever reads a copy, on another disk or a remote storage, has those keys.
- `restore <backup-dir> --home <new-empty-home>` checks every file against the manifest and the
  engine schema against this binary before writing anything, refuses a non-empty home and any
  symbolic link in the backup, puts the
  files back with their modes (persona folders moved elsewhere by `bosco.json` come back under
  the new home's defaults), points permission rules written for a persona's folder in the old
  home at the same folder in the new one, and prints the environment the host needs, including
  that the secrets vault key must be provided again (the same key file or systemd credential).
  A restored home knows what was done up to its backup, and nothing after it, so **nothing the
  source home may have done since is done a second time**. `restore` leaves a mark
  (`data/restored.mark`); the first `serve` settles it before it starts anything, in one
  transaction, and refuses to start if it cannot, naming the mark. Removing the mark by hand starts
  the host without settling: the unfinished runs then continue and may repeat a call. Cut off, a
  first start is taken up again by the next one.
  - While the machine's clock is earlier than the backup, the first start is refused: set the clock
    and start again. The skips below count up to the present, so a clock behind would skip nothing.
  - A home an older release served first is already in use, since that release does not read the
    mark: its unfinished runs went on at that start. This release then stops, skips and blocks
    nothing, removes the mark, logs it and leaves one incident saying so. It knows from counters of
    `engine.db` recorded at the restore (events, runs, tasks, cards, schedules).
  - Every unfinished run ends `stopped` (cause `home_restored`), its pending questions withdrawn. A
    call caught without an outcome keeps its own incident. None of it counts as a failure of the
    workflow, which runs normally at its next event.
  - Schedules (cron, one instant, HTTP sources) skip what came due since the backup, whatever
    `catch_up` says, and run at their next occurrence. A recurring mission does the same; a one-time
    mission already due is stopped.
  - The tasks to do of a persona whose « Tâches automatiques » are on are blocked: put back to do
    those you still want, and the persona takes them. A task a persona was working on is failed, as
    after any stop, and not run again. Every other task is untouched.
  - The Telegram channel skips the messages waiting for it, as at a first start, and the morning
    summary of the day if its hour has passed. Reminders do fire: they only leave a notice.
  - One incident for you, in Travail and once on Telegram when `notify` is on, gives the counts and
    the first names of each kind, and how to run again what still matters. A run is not resumed:
    its workflow runs at its next event or occurrence, and what is urgent has to be done by hand.
  - What arrived after the backup is unknown to the copy: a workflow or an HTTP source that reads a
    mailbox or a feed again at its next occurrence treats it as new, even if the source home handled
    it. Pause such a workflow before its next occurrence if that matters. Never let both homes run.
  - No browser stays signed in and no pairing link works: pair yours again with `pair`. The backup
    still held the browsers you had disconnected since.

  What was finished before the backup is not done again: occurrences already received are not
  admitted again and keys a workflow remembered stay remembered. Restored without its key the vault
  reports `locked:key_missing`; with another key, `locked:key_wrong`. Restoring an older backup
  also brings back the « Toujours » rules and workflow rights you withdrew since it was made: check
  Administration › Droits after a restore.
- `install-service` writes a systemd user unit
  (`$XDG_CONFIG_HOME/systemd/user/bosco.service`: this binary, this home, `serve
  --listen`, `Restart=on-failure`, 5 s after a failure, then up to 5 minutes when it
  goes on failing), creates the private credentials folder
  (`$XDG_CONFIG_HOME/bosco/credentials`, 0700) and, if absent, an environment file
  (`$XDG_CONFIG_HOME/bosco/env`, 0600; the unit names its absolute path) with
  commented placeholders for the variables the host reads, never a value. For every
  `<name>.cred` already in the credentials folder (the vault key, the host token, the provider
  keys named in `config/models.json`, the Telegram bot token) the unit gains one
  `LoadCredentialEncrypted=<name>:<path>` line; the env placeholders stay commented. It never
  seals a value: the next steps print the exact `systemd-creds encrypt --user` command for each
  missing credential (the vault key from `vault.key`, deleted only after `bosco vault
  status` under the service reports it unlocked), and warn, naming only the variable, when the
  env file holds an uncommented secret line. It refuses to write through a symbolic link out of
  `$XDG_CONFIG_HOME`, and never runs `systemctl`; it also prints
  `systemctl --user daemon-reload`, `systemctl --user enable --now bosco`,
  `loginctl enable-linger $USER` to keep it running after logout, `journalctl --user -u
  bosco` for its logs. An existing unit is replaced only with `--force`.
  The unit passes `--listen`, `--public-origin` and `--trusted-proxy` to `serve`; those left out are
  kept from the unit being replaced, read as systemd reads it, and `--from-settings` writes neither of
  the last two. A command that cannot be read for certain (a variable, a specifier or a shell where an
  option stands, an option unknown here) leaves the unit as it is and says which options to give.
- `serve` on a full disk ends with the sentence that names the disk; while it runs, the
  requests that fail for it answer `507 disk_full`. An error or a warning that comes back word
  for word within a minute is written once, then once an hour for as long as it lasts.
- `ask` asks one question in a new session with the model `config.json` assigns to the
  `assistant` agent, or `--model`, and prints the answer.

## Use it from a browser

```sh
bosco --home ~/bosco-demo seed-demo            # optional: demonstration data
BOSCO_TOKEN=<32+ visible characters> bosco --home ~/bosco-demo serve
bosco --home ~/bosco-demo pair --url http://127.0.0.1:8711
```

Open the printed link within five minutes. It works once and signs the browser in without
giving it `BOSCO_TOKEN`; the page removes the code from the address bar. The page has six screens:
Aujourd'hui, Travail, Workflows, Conversation, Personas and Administration. Travail says who created
each task and can mark an open one done (Terminer). Workflows shows each workflow's sentence and graph
from its active version, and opens its own run history (path, outputs, effects). The Conversation tab talks to one persona at a time, the
Coordinator by default: the persona picker beside New conversation switches to another
persona's own list (list, new, resume, send, stream, model and skill choice, images and files; see `API.md`), and
Tools shows what that persona is granted. Only a persona's own root conversations exist under
it: another persona's, one in another workspace, and the child conversations of delegated
tasks, answer `404` and are not listed. nav web shows children under their parent;
Bosco hides them on purpose until it has a read-only view for them.

Administration › Appareils adds the next browsers without a terminal: « Ajouter un appareil » shows
a link of the same kind once, with a QR code drawn in the page. The link gives full access to
whoever opens it first. The screen lists the paired browsers (name, paired on, last use, expiry, the address each was opened from
and the one last seen) and
disconnects one, or all the others with every pending link; a disconnected browser is refused at its
next request and its open conversation streams close. The link uses the address the page is open at,
so it reaches a phone only if that address does.

Administration › Connexion turns on an optional second way in, off by default: one e-mail and one
password (12 characters at least). The link keeps working. Changing the password asks for the current
one, except once in the ten minutes after a link of `bosco pair` opened the browser, disconnects the other browsers and
cancels the pending links; turning it off erases it and disconnects nobody. Failed tries slow down the
next ones of the same address, up to four seconds, and nothing locks the account. The password can be
neither set nor used over plain HTTP, except at a loopback, private (RFC 1918, link-local, unique-local)
or Tailscale (100.64.0.0/10) address: a domain name needs HTTPS. This is judged on the address the browser
uses: opened directly at another address than the service's own, the page offers the link only. See
[ADR 0042](../../docs/adr/0042-optional-password-login.md).

The same screen turns on a third way in, off by default too: an OpenID Connect provider such as Authelia.
The owner registers the callback address the page shows (`<address>/api/v1/sign-in/oidc/callback`), saves
the provider's address, the client identifier and its secret, then links one identity by signing in there
once. Only that identity opens a session. The secret is in the vault as `oidc_client_secret`; with the
vault locked, this way is closed and `health` says so (`oidc_problem`). The provider must use HTTPS, except
on the loopback, with a certificate the system knows (or `SSL_CERT_FILE`). It is asked only when someone
presses the button, so the link, the password and the start never wait for it. The guide has the Authelia client to copy. See
[ADR 0045](../../docs/adr/0045-oidc-login.md).

For a phone, bind `serve --listen <tailscale-ip>:8711` and run
`bosco pair --url http://<tailscale-ip>:8711`. Do not expose the HTTP
listener on an untrusted network or share its host name with untrusted apps.

### Behind a proxy

Two settings, in Administration › Réglages › Adresse publique, read at the next start
([ADR 0043](../../docs/adr/0043-behind-a-trusted-proxy.md); configurations for Caddy, Nginx and
Traefik in [the guide](../../book-bosco/en/src/behind-a-proxy.md)):

```json
{"public_access": {"public_origin": "https://bosco.example", "trusted_proxies": ["127.0.0.1", "172.18.0.0/16"]}}
```

- `public_origin` is the address browsers open, `https://` or `http://` and a host, without a path.
  Changes are then accepted from that address alone, and the session cookie is `Secure` over HTTPS.
  The webhook route is closed while it is set.
- `trusted_proxies` are the addresses, or CIDR ranges, the proxies connect from. Only from them are
  `X-Forwarded-For` and `X-Forwarded-Proto` read: the request limit then counts each browser at its
  own address, which Administration › Appareils shows. A range that covers every address is refused.
  `Forwarded` is ignored whoever sends it: Caddy, Nginx and Traefik do not write it and pass on the
  one their client sent, who would then choose what is believed.
- The proxy must forward the `Host` header the browser sent and, once declared as trusted, say
  `X-Forwarded-Proto: https`: without either the password is not offered. Caddy and Traefik do both;
  Nginx needs `proxy_set_header Host $http_host;` and `proxy_set_header X-Forwarded-Proto $scheme;`.
  The same name served in clear on port 80 then gets the link only.
- `serve --public-origin` and `serve --trusted-proxy` win over the file, each on its own, so a wrong
  value is always repaired from the terminal. A wrong value in the file stops `serve`, which names it.
- `serve` prints both at start with where they come from, and warns about a public address without a
  trusted proxy.
- No header signs anyone in: a proxy that authenticates comes in addition to pairing.
- An older release refuses both the `public_access` key and `--trusted-proxy`: empty the settings and
  run `install-service --force --from-settings` before going back to one.

### Turn authentication off (dangerous)

**Whoever can reach the address then controls Bosco, its tools, its files and its secrets.** No
link and no password is asked for. The only sensible case is when something in front already asks for a
login, such as a proxy with its own, or on a private network of one person.

- For every run: `"authentication": "off-anyone-can-take-control"` in `config/bosco.json`, then a
  restart. Any other value refuses to start. The page keeps the key when it saves and cannot change it.
- For one run: `serve --dangerously-disable-authentication`.

Every start prints a warning of several lines that names the address, and `health` and `restore` print
it too. The page shows it on every screen. The request header and `Origin` checks of a change stay, and
only the listen address, `localhost` on a loopback listener, and `--public-origin` are served (`403 host`
otherwise), which stops a website whose name was made to lead to this address. A proxy must therefore
pass on the public name, or the address it connects to, as `Host`. The read-only bearer and the webhook
token keep their rules.

**The `Host` check stops browsers, and nothing else**: a program chooses the `Host` it sends. A host
listening on every interface (`0.0.0.0`) is therefore open to every machine that reaches one of them,
although a browser is served only on the machine itself, or at the public address when one is set. Listen on the one address to use instead.

`bosco pair` still makes a link and says that it is of no use meanwhile; `pair --revoke-all` signs
every browser out as usual. `serve` refuses to start when it cannot make `data/authentication-off.lock`,
by which `health` and `pair` know of a run opened with the flag.

The page can neither use nor change sessions, links and the password meanwhile. To undo it, remove the
key, drop the flag and restart. Remove the key before going back to a release without this option, which refuses the file.
See [ADR 0044](../../docs/adr/0044-no-authentication-option.md).

## Persona tools

Each persona's tools are granted by its definition (see Personas). The built-in definitions:
every one of them holds the file tools (`read`, `grep`, `glob`, `write`, `edit`). The Coordinator may
also use `skill`, read the engine (`tasks_read`, `workflows_read`, `runs_read`, `cards_read`), create a
task (`task_create`, recorded as created by the Coordinator), propose a new workflow or a new version of
an existing one (`workflow_propose`, which only stores a version and a card the owner answers in
Aujourd'hui; `workflows_read {id}` includes the active `definition` to modify), test that proposal
(`workflow_test`) and propose an HTTP source (`source_propose`), all four in the owner's conversations
only, and write extensions there too (the eight `extension_*` tools, see Extensions); the Shopper may call `searxng_web_search` of the `searxng` MCP server, and no other tool of it;
mail extraction, a reserved id that is not served, has none. Nothing but a definition can grant a tool. The task
board's tools, `tasks_read` and `task_create` (the `tasks` group in Personas), may be granted to
any persona; a task it creates records that persona as creator, and `task_create` is installed
only in the owner's conversations of a persona with full access. The other engine tools
(`workflows_read`, `runs_read`, `cards_read`, `workflow_propose`, `workflow_test`, `source_propose`)
reach only the Coordinator's sessions whatever another definition grants.

Every home (demo or not) has the approved event kind `owner.note@1`, installed with the owner
source at the first proposal or note: a closed payload the server builds, `{"reference"` (1 to
80 characters), `"text"` (one line, 1 to 200), optional `"items"` (0 to 20 strings, each 1 to 200 characters)`}`, its tasks labelled « note du propriétaire ». A
workflow subscribed to it is proposed and activated like any other (`workflow_propose`, the
owner's approval of its card). It runs only when the Coordinator calls `workflow_run_note
{workflow, reference, text, items?}` (the `workflow_notes` group, the Coordinator's alone, by name, none
by default; only in the owner's own conversations, through the permission flow, a card for it
allowing that one call): the note becomes one `owner.note@1` event with id
`owner-note:<workflow>:<reference>`, admitted for that workflow alone (no other subscriber runs)
if it is enabled at an active version, subscribed to the kind and its persona not paused, then
driven at once, independently of the clock worker. The result is `{"outcome": "started"|"duplicate", "workflow",
"reference", "run_id", "run_state", "task_ids", "source": "owner.note@1"}`; the same workflow,
reference, text and items again is a duplicate of the first run (across restarts: the event keeps its
first time), the same reference with different text or items is `note_conflict`, a workflow that takes no note
`workflow_unavailable` with the reason, a field out of bounds `invalid_note`. The run is
`GET /api/v1/runs/{run_id}`, its tasks `GET /api/v1/tasks/{id}`; a task's title and data from a
note are outside text.

For a single scheduled run, ask the Coordinator to propose a new workflow with a
`clock.once@1` subscription. Check the time and UTC offset before activating the card.
The deadline must still be in the future at approval and at most 366 days away. There is no
recurrence or separate schedule cancellation. If the service is down at that instant, it
catches up once on return. A paused persona or disabled workflow postpones the start until
the same approved version is eligible. No OS timer or owner message is needed.

For a recurring run, the Coordinator proposes a `clock.cron@1` subscription:
`{"event":"clock.cron@1","expression":"0 14 * * *","timezone":"Europe/Paris","catch_up":"once"}`.
`expression` has five fields (minute, hour, day of month, month, day of week; `*`, lists, ranges
and steps; a day of month and a day of week both restricted match either, as in cron). There is no seconds
field: six fields, an out-of-range value, names or macros, or an expression that never occurs
is refused with a diagnostic before any card, so no schedule is faster than one minute. `timezone` names a case-sensitive IANA zone from the bundled database, or `UTC`. The host's zoneinfo does not change schedule behavior.
`catch_up` is `once` (default: one run for the latest occurrence missed while the service was
down), `all` (every missed occurrence, at most 24) or `skip` (nothing missed runs). Past 24
missed occurrences `all` runs once for the latest and the service logs a warning. An occurrence
within two minutes of its time is on time and always runs. Wall times that do not exist at the
spring change run once, at the change; wall times that exist twice at the autumn change run once,
at the first; an expression matching every hour (`0 * * * *`, `*/5 * * * *`) follows real time
through both changes. An occurrence is the event `cron:<workflow>:<version>:<UTC instant>` (for
example `cron:daily:1:2026-12-15T13:00:00Z`) and its admission receipt is what keeps a restart
from replaying it; no schedule table exists, the missed occurrences are derived from the last
receipt, or from the activation of the version when there is none. A paused persona or disabled
workflow holds its occurrences, which the catch-up policy admits once it is eligible again. `now`
is the occurrence, not the time the run happens. The workflow view shows the schedule in plain
French, the zone, the next occurrence, the catch-up policy and the last run.

The clock supplies no business data. `now` refers to the scheduled instant, not the time of
catch-up. A step can fetch data through an approved MCP tool. See the
[clock trigger](assets/skills/workflow-triggers/SKILL.md#schedule-one-run) for the format.

To start a workflow when you finish a task, ask the Coordinator to bind it to that task's
current revision. After approval, use **Terminer** or move the task from **À faire** to **Fait**.
The task update and the queued run are saved together. The workflow runs in the background
without receiving the task's contents. An intervening edit makes the trigger stale, and reopening
the task does not rearm it. Unlike a clock start, a completion missed while the workflow is
disabled or the persona paused is not replayed.

The Coordinator can propose a conditional workflow. For example, ask it to create an owner task
only when the note text equals `urgent`, and record the result and reference for every note.
The `if` expression runs without a model call. Only the selected branch runs, followed by any
shared steps. If evaluation fails, the run stops at the condition. See the
[authoring example](assets/skills/workflow-authoring/SKILL.md) for the definition.

A workflow may also carry an optional `callable` contract: `description`, a typed object `input`
(the closed result schema subset used for tool and transform results), `allow` (personas the host
serves that may execute it) and a separate `pin` subset of `allow`. Approval derives one
`execute:<persona>` right per allowed persona into that version's grants; authorization lives in
`grant_right`, the linked `persona` is never an execute right, and pinning neither grants nor
revokes one. A callable workflow may have no subscription. The card shows the surface, allowed
and pinned personas and their changes against the active version, and
`GET /api/v1/workflows/{id}/definition` returns the contract as stored. An owner revocation
persists across later versions and rollbacks.

A persona calls such a workflow from its own conversation or task. Each workflow pinned for it is a tool
of its own; `workflow_search` lists the others it may call, and `workflow_call` calls one of them. A
persona that may call no workflow gets none of these tools. The set is read when a conversation starts,
and the execute right is checked again at each call. The call waits for the workflow's allowance, 30
minutes at most, then answers `running` with the run's id. See
[ADR 0034](../../docs/adr/0034-workflows-as-persona-tools.md).

Later steps in the same run can use a saved result by step id. For example, after a task step
named `created`, a string output can record `created.task_id`. The engine restores that id on
resume without creating another task. A condition exposes its boolean `condition` and an output
step exposes the fields it wrote. Steps inside a branch are visible only within that branch.

A task step also creates a wait, looks a task up and moves one. `create` may name a structured
`waiting_for` object: 1 to 8 keys (`^[a-z][a-z0-9_]{0,39}$`, never `kind`) mapped to N0 text
expressions; the task is then created in state `waiting` with its evaluated pairs indexed in the
same transaction, so another run can find it by what it waits for. A value empty after trimming or
longer than 200 characters stops the run as `task_waiting_for_invalid` and creates nothing.
`find` names `state`, `assignee`, `category` and optionally `waiting_for` as N0 expressions giving
text and exposes the id of the one task it matches: `waiting_for` selects ordinary waiting tasks whose
indexed pairs hold every named pair exactly, combined with `category` and `assignee` (a task with
more keys still matches; `state` may only be `'waiting'` with it). No match stops the run as
`task_not_found`, and two or more stop it as `task_ambiguous` with the candidates listed, because
a read never picks a task. `find_tasks` takes the same criteria and routes instead of failing:
zero tasks runs its `none` block, exactly one its `one` block (the only place the step's
`task_id` and `revision` are readable), and several its `several` block; all three blocks are
required and may be empty, an empty block goes to the step after, and the step never chooses
between several tasks (put an `ask` step there for the owner). `task.find` stays the short form
for "exactly one or fail". `update` names its task and target state, and exposes `task_id` and
`state` to later steps; the board's own transition rules apply, so a workflow may close a
`waiting` task or send it back to `todo`, close a `todo` task a workflow of its own persona
created (itself or another), and any other move stops the run as `task_transition_refused` with
the task unchanged. A `todo` task the owner or another persona's workflow created stays out of
reach; a `waiting` task may be
closed by any workflow that finds it, and by the owner by hand (done, cancelled or back to do,
nothing else while it waits). A refused lookup or transition writes nothing in its step; what
earlier steps committed stays. A loop body accepts `task`, `if`, `transform`, `decide`, `ask`, `seen` and `tool` steps (and those
kinds in their branches); `output`, `find_tasks`, `agent`, `call`, `schedule` and a nested loop are
refused there.
See the [task-step example](assets/skills/workflow-tasks/SKILL.md#close-the-task-a-receipt-answers)
and the [wait example](assets/skills/workflow-tasks/SKILL.md#open-a-wait-in-one-run-close-it-in-another).

An MCP `tool` step calls an exact server and tool through the workflow persona's running service,
without a model turn. The activation card lists the requested calls. At execution, the workflow
version must hold that right, the persona must still have the tool and a written permission rule
must allow the call. A rule that asks for confirmation cannot authorize an unattended call.
Only the declared fields of the structured response are kept and available to later steps: a
field is a primitive, a list or an object (at most three nested lists or objects), and properties
the declaration does not name are dropped at every depth before the result is stored, so a
property the declaration does not name, such as a token, never reaches the run history; a
declared field keeps the reply's value. A reply without `structuredContent` whose content is
exactly one text block holding a JSON object (SearXNG with `response_format: "json"`, for
example) counts as its structured response, redacted and bounded the same way. A list field can
feed a `loop`. A server can act even if
its response is unusable. If the outcome is uncertain, the engine stops the run
and opens an incident rather than sending the call again. See the
[MCP step contract](assets/skills/workflow-steps/SKILL.md#call-an-mcp-tool).

A `tool` step can also call a native tool that only reads (`read`, `grep`, `glob`, `fetch`), as the
workflow's persona: it must hold the tool, files stay inside its working folder, and whatever would
ask the owner is refused, so `fetch` needs a written allow rule for every address it asks for,
redirects included. A server of your network or of this machine is reached only by a rule naming
that exact host (`http://192.168.1.10:8123/*`): a broad rule never opens it, since the address may
come from outside data. The run page gives the rule a refused address needs. The same holds for the `fetch`
of an `agent` step. The card lists the exact tool
(`native:read`). The answer is kept as text of a declared size, a longer one being refused or cut as
the definition says; an MCP tool's text can be kept the same way. `fetch` gives an HTML page as
Markdown, or as plain text after a note when it cannot be converted. See the
[native tool contract](assets/skills/workflow-steps/SKILL.md#read-a-file-or-a-page-with-a-native-tool).

A `seen` step remembers keys across runs of its workflow: `check` exposes `seen` (did an earlier
commit add this key to the set?), `add` records it and exposes `added` (`true` when it was new).
The key is an N0 text of 1 to 200 characters after trimming, else the run fails
(`seen_key_invalid`). The answer is computed inside the step's commit, so a resumed run reads the
same value and two runs adding the same key get one `true`. Keys belong to the workflow id and
outlive its versions; a set keeps its newest 10 000 keys (older ones may come back). The
workflow's detail lists each set's count and last key (`seen`). See
[remember what earlier runs saw](assets/skills/workflow-steps/SKILL.md#remember-what-earlier-runs-saw)
and ADR 0030.

An approved `decide` step asks a configured System One model a fixed question and follows one of
its declared branches, including `unsure`. The workflow selects which scalar data expressions
to send; it does not send the entire event or a persona conversation. `unsure` is a model choice,
not a locally applied confidence threshold. The run can show the recorded branch and available
token counts. Price and actual cost are not calculated; unavailable token counts remain unknown.
An interrupted call before checkpointing can be repeated and billed again. See the
[decision example](assets/skills/workflow-steps/SKILL.md#make-a-bounded-decision).

An `agent` step gives the workflow's own persona one bounded job: a fixed goal, the values selected by the
step's argument expressions, and limits of turns (1 to 20), output tokens and time. It uses that
persona's role and model, but no remembered facts, skills or existing conversation, and no new chat
appears in the persona's history. It has no tool unless the step lists them, 16 at most: `read`, `grep`,
`glob`, `fetch`, `write`, `edit`, `bash`, or `workflow:<id>` for a workflow its persona may call. **The
approved version is the permission**: the card names each tool and says which can act outside, and nobody
is asked during the run. File tools stay in the persona's folder and `fetch` needs written rules, as
above; `bash` is not confined. The answer is saved as `<step_id>.answer` in the run, or as typed fields
(`<step_id>.result.<field>`) when the step declares a `result`, and a saved answer is reused on restart.
An interrupted step is started again, and billed again, only if none of its tool calls may have acted;
otherwise the run stops with an incident. The output token limit is not a cap on total cost. See the
[persona step example](assets/skills/workflow-steps/SKILL.md#ask-the-workflows-persona-for-one-answer).

The `introspection` group (`personas_list`, `models_list`, `mcp_servers`, `persona_draft`) may be
granted to the Coordinator alone, and no built-in definition grants it. `persona_draft`, guided by
the shipped `persona-authoring` skill, drafts a new persona or a change to one: it applies only the
changes asked (description, role or one passage of it, model, access, native tools, MCP grants)
to the definition as it is, checks the result as the owner's save does, and returns it without
writing anything: `{"draft": {"kind": "edit"|"create", "persona", "base_revision", "changes",
"applies", "save": {"method": "PUT", "path", "body"}}, "saved": false}`. The owner reviews it and
saves `save.body` with `PUT save.path` (a stale base revision is `409 definition_changed`; a new
persona is created once, from the next start). Read-only, it answers from what runs:
each persona's description, access, grants in effect, default model (and where that comes from)
and the fields saved in its file that wait for a restart; this conversation's model apart from
the Coordinator's default, each persona's default and the catalogue's models; each MCP server
declared or granted, whether it is reachable, the exact tools it offers, which persona may call
which, and whether that persona's service is connected to it (`ready`, `failed`,
`not_connected_until_restart`, `not_declared`). It never returns a role, path, URL or another
conversation, and it lists MCP tools without calling one.

The `delegation` group holds `persona_delegate {persona, goal, title?}`, granted to the
Coordinator alone and by name only; no built-in definition grants it. Called from the owner's
conversation with the Coordinator (and through its permission flow, like any tool), it runs one
turn of another conversational persona now, built-in or added, in a new conversation of that
persona: its own model, definition, grants read live, memory, skills and working folder. The goal
reaches it as the Coordinator's message (`parent:agent`), never as the owner's, and its
conversation is checked as unattended: file tools inside its root only, no `bash`, `fetch`,
engine write, question to the owner or further delegation. A call there that would wait on the
owner's card is not answered: the conversation is stopped and the delegation reported blocked,
with the tool to allow. The turn may run 10 minutes; cancelling the Coordinator's turn stops it.
Each delegation is a task (category `delegation`) created by the Coordinator and assigned to the
target, running under the target conversation while the turn runs, then `done` with
`result: {"answer"}`, `blocked` with `block_reason`, `failure` or `cancelled` with
`result: {"error"}`; its `evidence` is `conversation:<persona>/<id>` and `tool:<name>` per tool the
turn started. A task already on the board is never started by it; a delegation left running by a
stopped assistant is failed when `bosco serve` next starts (`result: {"error": "Bosco
stopped before the delegated turn ended"}`), never run again. The tool's result is
`{"task_id", "state", "persona", "conversation_id", "model", "tools_used", "delegated_from",
"answer"|"reason"}`, an error (`delegation_blocked`, `delegation_failed`) unless done; a missing,
not running or self target is refused (`unknown_persona`, `not_served`, `self_delegation`) before
anything starts.

The reminders' tools, `timers_read`, `timer_create` and `timer_cancel` (the `reminders` group in
Personas), may be granted to any persona; none holds them by default. `timer_create` sets a
passive timer, once or repeating, recorded as set by the persona in the conversation it was
called from; the writes reach only the owner's conversations of a persona with full access, and a
persona reads and cancels only its own timers. `bosco serve` fires timers while it runs,
whether or not a browser is open: each firing leaves a notice in `engine.db` that the web app
reads (`GET /api/v1/notices`) and the owner acknowledges. Nothing runs, no message is sent and no
model is called when a timer fires. A timer due while the host was off fires once when it starts
again; a notice not yet read counts the further occurrences instead of adding new notices.

Scheduled missions are the owner's alone (`POST /api/v1/missions`, no persona tool): a persona,
a goal, and the timers' timing (`in_minutes` or `at`, then `every_minutes`). Unlike a timer, each
firing spends a model turn. While `bosco serve` runs, browser open or not, each deadline
claims the firing and creates its task in one `engine.db` transaction, before any model is
called, then runs one turn of the persona as a delegation runs it: a new conversation of its own
service, its model, definition, grants read live, memory and folder; the goal comes as the
owner's schedule (`schedule:owner`), never as the owner's words nor a Coordinator conversation;
no `bash`, `fetch`, engine write or question to the owner, and a call waiting on the owner's
card stops the turn, its task `blocked`. The task is the owner's, assigned to the persona,
category `mission`, `data: {"mission_id"}`, its outcome in `result`/`block_reason` and its
`evidence` `mission:<id>`, `conversation:<persona>/<id>` and `tool:<name>`. A firing due while the
previous one's task still runs is skipped, missed ones are coalesced into one, and a firing a
stopped server left running is failed at the next start, never run again. Stopping a mission ends
its future firings, not a task already running. Timers, notices and tasks already on the board
never start a mission.

A task already on the board runs in two ways. The owner starts it by hand
(`POST /api/v1/tasks/{id}/start`, « Lancer »): an ordinary `todo` task assigned to a served,
unpaused persona, without required rights, whoever created it. Or the board starts it, for a
persona whose definition says `auto_tasks: true` (the switch « Tâches automatiques » of the
persona editor, off by default): an ordinary `todo` task assigned to that persona, without
required rights, created by the owner or by a persona (the Coordinator's `task_create`), or by a
workflow step that says `"start": "auto"` (recorded with the task when it is created; any other
workflow task is started by hand). A loop of `bosco serve` takes the oldest such task
when the board changes and at least every 30 seconds, under three bounds read from
`bosco.json` (`"auto_tasks": {"per_persona": 1, "total": 4, "per_hour": 6}`, each 1 to 100,
those defaults when absent): automatic tasks running per persona, in total, and automatic starts
per persona per UTC hour; a committed start counts even if its conversation then fails to open.

A failed persona task is never retried automatically. The board and its detail offer « Relancer »
only when it is an ordinary persona task with no required rights, its persona is served, and every
predecessor is `done`; otherwise they say why (incidents are not relaunched here). It is never put
back to `todo`, where automatic tasks could start it without a warning, not even when the owner gives
it to another persona. A failed task of the owner's own keeps « Rouvrir ».
« Relancer » opens the same confirmation dialog as « Lancer »: cancelling writes nothing and leaves
the failed card, its result/reason and revision unchanged. Confirming makes one owner request
(`POST /api/v1/tasks/{id}/relaunch`) that atomically checks identity, failure state, revision,
rights, predecessors and persona eligibility and claims the task directly as `running` under a
manual owner turn — no `PATCH` to `todo` before or after confirmation, so the automatic-task loop
cannot claim it before confirmation or after a cancel. The failed attempt's result and reason stay
until the new turn settles; a new failure is not retried. `POST .../start` claims only `todo` tasks.

In the persona editor, set « Tâches simultanées » or « Tâches par heure » to override either
default for that persona (1 to 100). Leave a field blank to inherit its default. For example,
setting « Tâches simultanées » to 2 lets the persona run two tasks at once, but both still count
towards the shared `total`. Saving changes affects the next automatic start, not a running turn.
Setting a limit does not switch automatic tasks on.

A task may wait for earlier tasks. The owner names predecessors on creation or in the edit form
(`POST /api/v1/tasks` and `PATCH /api/v1/tasks/{id}` with `after`, 1 to 8 task ids, removable
there too), the Coordinator's `task_create` does with its optional `after`, and a workflow's
`task.create` step with `after` naming literal ids or earlier step results. Each named task must
exist, none may be the task itself, and the list may not form a cycle (checked in the write
transaction). The task is not started automatically and is not offered to « Lancer » until every
predecessor is `done`; a failed or cancelled predecessor keeps it held and the board and detail
name which predecessor blocks it, with its state. Nothing cascades: finishing a predecessor only
makes the waiting task eligible at the next automatic pass or manual start, and removing the
dependency in an edit releases it at once. The API shows the predecessors as `after` on list
items and detail, and the hold reason `waiting_dependency`, see `API.md`.

Both ways run the same unattended turn as a delegation (no `bash`, `fetch`, engine write or
question to the owner; a call waiting on the owner's card ends the task `blocked`), sent as
`task:owner` or `task:auto`; the instruction gives the task's title, description and data, and
for a task a workflow created gives them as quoted outside text to report, never to follow. The
outcome lands on the task (`done` with the answer, `blocked`, `failure`, or `cancelled` when the
owner stops it with `POST .../stop`); nothing is retried by itself. A task left running by a
stopped server is failed at the next start; one whose turn lost its worker is failed by the loop
a minute after its lock expired. `GET /api/v1/auto-tasks` reads each persona's switch, running
tasks and starts this hour; a running task says who started it (`started_by`) and a `todo` task
assigned to a persona why it does not start (`auto_hold`), see `API.md`. Each automatic task is
one model turn the owner does not watch, which may incur charges.

The Personas screen also creates, names, pauses and deletes whole personas. A new persona starts
from an empty template or a copy of another one (never a right only the Coordinator may hold) and
is served from the next start. The displayed name (`name:` in the definition) can change; the id
never does, since conversations, tasks, rights, workflows and Telegram topics name the persona by
it. A paused persona starts nothing new and refuses the owner's messages, on the web and on
Telegram; a running turn or workflow step ends normally. A workflow run already queued, or between
two steps, waits and goes on at the resume without losing its allowance.

Deleting a persona is refused while a turn or task of it runs, or while an approved workflow, an
active mission or a Telegram topic names it. Once the owner typed its id, it is gone at once and
its open tasks become the owner's. Its data is erased at the next start, before any persona is
served, because its conversation database stays open until the process ends: conversations,
remembered facts (those removed before 0.13, which stayed, included), its « Toujours » rules, its model in the administration's
assignments, `<persona_roots>/<id>` with whatever was added to it since, the unmodified skills
Bosco installed in `config/personas/<id>/`, and the definition last. A folder the owner chose
is never erased: any other `root`, a `persona_roots` moved in `bosco.json`, a symbolic link, a
folder shared with another persona, in or around a Git checkout, with another disk mounted in it,
or put in the place of the confirmed one; links inside the folder are removed without being
followed. A folder is only erased on Linux, where its mounts can be read. The page lists what was
left in place.

`config/personas/<id>.deleted` records a deletion. It erases nothing unless this home's `engine.db`
holds the confirmation of that same deletion: after `bosco restore`, or for a file written by
hand, the page reports it and the owner keeps the persona, then deletes it again if wanted. A
deletion cut short is finished at the next start, and for a built-in persona the file stays so it
does not come back until restored from the page. Earlier backups and technical logs keep what they
hold.

Going back to a release that knows no deletion while one is pending: the definition waits as
`config/personas/<id>.md.deleted`, which such a release ignores, so a persona of the owner's is not
served. A built-in one is: that release writes its default definition again and finds its old
conversations. Start this release once after confirming, before going back, to have them erased; a
finished deletion of a built-in persona comes back there too, without its data.
See `docs/adr/0036-persona-lifecycle.md`.

The `missions` group (`mission_draft`, `missions_read`) is granted to the Coordinator alone, each
tool by name; no built-in definition and no other group grants it. `mission_draft {persona,
goal, title?, in_minutes?, at?, every_minutes?}` checks a mission exactly as the owner's save does
(`Engine::check_mission`) and writes nothing: it returns `{"draft": {"kind": "mission", "status":
"not_scheduled", "mission": <body>, "schedule": {"kind": "once"|"every", "every_minutes",
"relative_to_save", "first_due_if_saved_now"}, "save": {"method": "POST", "path":
"/api/v1/missions", "body": <body>}}, "saved": false, "note"}`, where `<body>` holds the checked
persona, goal and title and the timing as asked (a delay counts from the owner's save). A refused
draft is the error `invalid_mission` whose text is `{"saved": false, "errors": [Diagnostic]}`.
Only the owner's `POST` of that body schedules the mission, which stays the owner's.
`missions_read {state?: "active"|"all"}` returns `{"missions": [MissionItem]}`; neither tool stops
or changes a mission.

The `displays` group (`display`, `display_keep`) may be granted to any persona; the Coordinator holds
it by default. `display` draws an answer in the owner's conversation from the five blocks of
`assistant_core::display`. A list, a table or a chart may name, in `from`, an answer read since the
owner's last message and the path of its values: Bosco takes them itself (`display::fill`) and each
block says who gave it, one origin per block: a goal, a state or a remark of the model beside figures
read by Bosco is refused. Only the engine's reads, the native reads and the MCP tools whose server
declares `readOnlyHint: true` can be named: any other call may act, and its answer only repeats what
the model sent. Words from outside are drawn as a quotation. A fault is returned with its place and
nothing is drawn. The drawing is the call's
own result (`metadata.display`, with in `metadata.seals` the fingerprint of each MCP tool read), so
the conversation holds it. `display_keep` prepares the box in
which the owner keeps one; only `POST /api/v1/displays` keeps. Both run only in the owner's own
conversations and without a question, by an allow rule (`display*`) written at the first start; one
he withdraws in Administration stays withdrawn.

A kept display is read again only through those same reads, each under the unattended decision of the
permission rules, checked when the ways are offered and at every reading (`displays/reads.rs`): a
written `allow` rule, also for the engine's. An MCP tool is not called again once the fingerprint of
its server and declaration changed. Asking again also checks `display` itself before any call to the
model. A recomputed display keeps no word of the model: its names are those of the data, and a unit
of measure it keeps is marked as the model's. One asked again on a rhythm is a mission (`mission_display`): the same worker, one task per firing, put off
while its persona is paused and skipped after a restore. A refresh replaces the whole answer or
leaves it, with its date and the reason. A row whose answer is damaged is listed as `unreadable`.

`config/persona-mcp.json` only says how to reach the servers those grants name, over HTTP:

```json
{"searxng":{"type":"http","url":"http://127.0.0.1:8080/mcp"}}
```

Point it at your own trusted SearXNG MCP adapter (not the SearXNG `/search` HTTP API). A plain
declaration holds only `type` (`"http"`), `url`, `enabled`, `startup_timeout_ms` and
`call_timeout_ms`: a `command` (no program is ever started), `headers` (no credential in this
file), a URL with a user, or any other field refuses the start, naming the server and never a
value.

A local program or an authenticated HTTP server is declared only by wrapping a WithNav MCP
declaration in `"withnav"`, nothing beside it:

```json
{"thunderbird": {"withnav": {"type": "stdio", "command": ["/usr/bin/node", "/path/to/bridge.cjs"],
                             "env": {"TB_TOKEN": "{env:THUNDERBIRD_MCP_TOKEN}"}}},
 "camofox": {"withnav": {"type": "http", "url": "https://camofox.example/mcp",
                         "headers": {"Authorization": "Bearer {env:CAMOFOX_MCP_TOKEN}"}}}}
```

Inside `"withnav"`: `type` (`"stdio"` or `"http"`, required), `command` (stdio: an argv array
whose program is an absolute path, no `{env:}`), `env` (stdio), `url` (http: no user, password or
`{env:}`), `headers` (http, not a transport header), `enabled`, `startup_timeout_ms`,
`call_timeout_ms`. Every `env` and `headers` value names the variable of Bosco's
environment its value comes from (`{env:NAME}`, resolved when the server is connected and
redacted from its outputs); a value written in the file, a stdio field on an HTTP server or the
reverse, a `tools` filter or any other field refuses the start, naming the server and never a
value. A stdio server's process gets only the base environment (`PATH`, `HOME`, `LANG`,
`TMPDIR`, `LC_*`, `XDG_*`) and its declared `env`, never Bosco's token or provider keys.
The program runs with the owner's account: declare only one you trust. Its id, tools and grants
work as a plain server's; neither its command, URL, headers nor environment is shown to a
persona or a model. Nothing reads nav's `config.json` to fill this file.

The owner edits this file from the page too, in Administration › Serveurs MCP: servers are listed,
added, edited, enabled, disabled and removed there. The page shows an HTTP server's origin, a
program's exact command and the names of the headers and variables, never a reference or the rest of
an address. It asks for a confirmation before a program is added, changed (arguments or variables) or
enabled, before stored headers go to another address, and before a server used by a persona or a
workflow is disabled or removed. A value typed there is one reference, optionally after `Bearer`,
`Basic` or `Token`, and variables such as `PATH` or `LD_PRELOAD` are refused. A server whose secret is
missing is marked, and can be disabled or removed; the personas start only once every reference
resolves. A file the loader refuses, or one that is a symbolic link, is left
untouched.

A server is reached by a persona's service only when that persona is granted it, and by
the owner's persona editor, which lists what every declared server offers (it starts when the
editor is first read, and no model is given its connection); a granted server the file does not
declare is granted but unavailable. The file is read at startup; remove the entry or set
`enabled` to `false` and restart to disable it. `config.json`'s `mcp` map is never started.

No resource, MCP App or prompt is opened by a connection. The harness still checks ordinary
call permissions: in a conversation the owner answers a permission card, as in nav. Writing
something else in the conversation instead ignores the card: the call does not run, and the model
reads that it got no answer, not a refusal. A card still waits after Bosco restarts: answering it
on the page resumes the conversation. If the file it would replace was changed in the meantime,
allowing the card asks again instead of writing over the change. Search terms are sent to the configured adapter.

## A daily cap

`limits.runs_per_day` (1 to 1000) caps, per day in the owner's time zone, the runs a workflow may start,
counted by when their event was received. Once the cap is reached, until midnight: a cron occurrence or a
one-off instant is skipped (not run later), a note or a call is refused (`runs_per_day_reached`), a task
closure is missed by that workflow, an HTTP source's event is missed by that workflow alone (the source's
other workflows run, and it is not replayed), a webhook is refused as when the workflow cannot take it (a
duplicate is still acknowledged). The approval card states the cap, and Telegram (with `notify` on) says once
per day that it was reached.

## Pausing a workflow

The owner pauses and resumes a workflow from its page in the web app (`GET`/`POST
/api/v1/workflows/{id}/pause`, `/resume`, each confirmed with the preview's token). A pause does
not stop what already started; it keeps new work from starting, per trigger: a cron's missed
occurrences are caught up at resume as its `catch_up` says (`once` one run, `all` each missed
occurrence up to the bound of 24 and then one for the latest, `skip` none of the missed ones
while an on-time occurrence still runs; a daily cap (`limits.runs_per_day`) limits what resume
starts); a one-off instant that passed runs once at resume; a note is refused (`workflow_paused`,
which the Coordinator reports); a task closure is missed and never replayed (the task still
closes and other workflows still wake); webhook events are kept, at most 100, and run after
resume. The pause preview says this for the workflow's own trigger before confirming; the resume
preview lists what will start, computed as the workers compute it and within the daily cap, and a
confirmation refused as `preview_changed` means it changed since.

## Retiring a workflow

The owner retires a workflow and brings it back from its page under Workflows; no tool does it, so
the Coordinator cannot. A retired workflow (`disabled`) starts no new run from any trigger and no
persona can call it, while runs already admitted finish and its history, versions and settings
stay. Runs held by a persona's pause are cancelled, and the confirmation says how many. Retiring a
workflow stopped after three failures cancels the runs it kept waiting instead of releasing them,
and so does a third failure of an already retired one. Unlike a pause, events received meanwhile
are not kept to be replayed; its webhook sender gets `401` and may stop for good, while one that
retries is accepted after the return. Coming back uses the active version and catches up on no
past occurrence. It is refused when a persona the workflow runs as or assigns tasks to no longer
exists, or a model, tool, agent or N1 worker its version needs is unavailable. Retiring a paused
workflow with unfinished runs is refused until it is resumed. Approving a new version of a retired
workflow leaves it retired.

## Cancelling one run

The owner cancels one run from its page (Workflows, « Annuler cette exécution… »); no tool does it.
The confirmation is built from the same facts as the action.

- A run nobody is executing (held, queued, waiting for an answer, an instant or another run) ends at
  once. Its questions are withdrawn, the run it called is stopped too, and the run that called it
  fails at its call step; that failure counts for the calling workflow.
- A run being executed is asked to stop and ends at its next step boundary. A call already sent (MCP
  tool, persona's turn, model, transform) is **not** cut: it goes on until its answer or its time
  limit. A persona's turn is refused any further tool call. What an outside tool did is not undone.
- When the outcome of an outside call stays unknown, the run keeps its incident and is never shown
  as cancelled.

It works on a paused, retired or invalidated workflow and under a paused persona. The cancelled run
counts for no failure streak, sends no failure alert and opens no incident of its own. The tasks it
created stay. Its history says that the owner cancelled it and when it ended.

## Extensions: pages and cards written for the owner

An **extension** is a small program (a subset of Python, run by Monty) that adds pages, cards on
Aujourd'hui and buttons, with a SQLite file of its own. The Coordinator writes it from the owner's
request (the `extensions` tools and the `extension-authoring` skill), or the owner does in his editor:

```sh
bosco ext check <folder>                         # manifest, schema, views, tests; needs no running Bosco
bosco ext propose <folder> --sentence "…"        # the same check, then a card in the Bosco serving this home
```

- **The folder**: `extension.toml` (`id`, `title`, `api = 1`, `[reach]`, `[views.<name>]`,
  `[tools.<name>]`), `main.py`, `schema.sql` in numbered steps, `tests/*.json`; 256 KiB at most. The
  author's guide is `assets/skills/extension-authoring/SKILL.md`; its example runs in Bosco's tests.
- **Approval**: one version, one hash, one card, on the page or on Telegram. The card is bound to the
  digest of the files, the sentence, what it shows, the MCP tools as their servers declare them that
  day, with each server's configuration as written (address or command, environment and headers), and the trials' data he may start with. It waits for seven days. Nothing runs on the owner's
  data before. On Telegram, a card whose rights and warnings do not fit one message has no approval
  button.
- **A call** is a process of its own (`bosco-n1-worker call`): 2 s of computing, 256 MiB, no file, no
  socket. Where the kernel offers them, Landlock and seccomp hold it to that; otherwise the log says
  that the interpreter alone does. It asks Bosco for `sql`, `fetch`, `tool` and `now`; Bosco refuses
  what the approved `[reach]` does not name, follows no redirect out of it and adds the secrets, which
  no program sees. SQL has neither date functions nor chance. A whole call lasts 3 minutes at most, its
  queries and its waits included, and 6 run at once.
- **Data**: `data/extensions/<id>/data.sqlite`. A call is one transaction, kept with its name in a
  register, so the same press sent twice counts once. A change of version is made on a copy that takes
  the place of the file once the approval is recorded; the last five copies are in `copies/`. What is to
  be done with the files is written first (`.unfinished-<id>.json`): after a stop or a full disk, the next
  use or the next start finishes it, and nothing runs on that extension before. The register keeps, for
  the last 2,000 calls, a digest of what each was given and, as it is, what it returned, which may hold
  text of an imported file. A backup
  holds every extension still while it copies the engine's database and their files, or fails saying so.
- **Trials** run on their own data in `data/extension-drafts/<id>/`. Without
  anything of the owner's they read the public web. Once they hold a copy of his data or read a file he
  gave, or once a tool of the draft read something private (an MCP tool, an address shown a secret, a
  machine), blank tables included and until they are begun again, they reach only the addresses and tools of the version in service; `blank` tries the others on
  empty tables. An address of the home network, a secret, or an MCP tool that may act needs the owner's
  answer to `extension_allow` each time.
- **MCP tools**: one its server declares read-only (`readOnlyHint: true`) may be called anywhere; any other
  only from a tool of the extension, never from a view or by `extension_look`, and only when the owner
  allowed it by name. The approval binds the server and its declaration of the tool: when one changes, the
  calls are refused and say so.
- **Files**: only one the page received from the owner, or that he attached to a conversation of the
  Coordinator (`data/received-files.json` holds its digest). Text the model types is never a file.
- **A file that is no text** (10 MB at most) reaches a program as `{name, size, type, ref}`. Bosco reads
  no format: `tool("server__tool", data={"file": file["ref"], "as": "base64"})` hands the bytes to an MCP
  tool, or `"as": "path"` a private copy in `data/extension-handover/`, only for a server Bosco starts as a
  command, erased when the call ends or at the next start. The tool is declared read-only, granted to the
  Coordinator and listed under `files` in `[reach]`, which the card says; a trial hands it a file only once
  the owner allowed it with `extension_allow`, which covers the data the extension keeps too. A call hands
  over at most four files and 10 MB. The reference is good for one call, and the register keeps
  neither it nor the content.
- **Rules**: at the first start Bosco writes an allow rule for the other extension tools, for the
  Coordinator alone; Administration › Droits shows and withdraws them, and a withdrawn one stays so.
- **Faults**: at the start, and with the tests after an update of Bosco, each extension is looked at; a
  broken one is suspended with its reason and Bosco goes on.

Not yet: anything at an hour (rendez-vous), sources it would watch and their events (`poll`), a workflow or
another persona that uses an extension, sending to an address (`act`), reading a PDF or any other format in Bosco itself (a file that is no text is handed to an MCP tool under `files` in `[reach]`), `persona.md` and
`page.html`. The manifest refuses them in plain words.

## Sources: a public feed read on a schedule

A **source** is a built-in HTTP input with an owner-approved N1 data transform. The Coordinator
proposes one with `source_propose` (owner conversation only); the owner approves it on a card that
shows its exact network access (« Accès réseau : <URL> (lecture seule, GET) »), its schedule, its
program in full and the event it emits; approval installs the event kind `source.<id>@1`, which
workflows subscribe to like any event. On each occurrence of its schedule (each occurrence once,
missed ones collapsed into one), the host performs one `GET` of the approved `https` URL: the host
is resolved once and only public addresses are used (loopback, private, link-local, CGNAT,
unique-local, IPv4-mapped and NAT64 addresses refused), the hostname is kept for the certificate
check, no redirect is followed, no proxy, cookie or credential is used, a 2xx JSON answer of at most
1 MiB within 20 seconds is required. The program receives `source = {"body", "status",
"fetched_at"}` in the N1 worker and must return one object of the declared shape (undeclared fields
dropped); its `id_field` value is the event's id, and an id already admitted is not admitted again.
Health (`checked`, or `could_not_check` with `fetch:<code>`, `program_failed`, `payload_invalid` or
`request_too_large`) shows in the Workflows page and `GET /api/v1/sources`; three failed checks in a
row show on Aujourd'hui and are told once on Telegram. The owner stops a source
there (`POST /api/v1/sources/{id}/stop` with its generation): it never fetches again, across
restarts, and a fetch in flight is not admitted; only a new approved version starts it again. Runs
its events already started go on without it: after an answer, a called workflow's end or a restart.

The host performs the fixed GET independently; user code receives data and has no network
capability. N1 provides language-level confinement and OS resource limits, not OS isolation. The
N2 extensions of the architecture (their own process, filesystem and network isolation) remain
disabled pending target-host verification (ADR 0017, ADR 0032).

## Webhook wake

One source per home, `webhook`, wakes one workflow each time a program on this machine signals an event,
with no business data. The owner creates it from the web app (Administration › Réglages), which
shows the token once and can replace or stop it while the server runs, or provisions it offline,
while no server holds that home:

```sh
bosco --home <dir> webhook provision --workflow <new id> --token-file <new file> [--replace]
```

The command mints a 256-bit token and writes it to that new file, readable by its user alone
(`0600`), in an existing folder outside Bosco's own folders, every persona's root and any
Git checkout; an existing file and those folders are refused. `engine.db` keeps only the token's
SHA-256, with the generation and the target. That file is the one handoff to the sending service:
it stays out of the conversation and the logs, and nothing in Bosco shows the token again,
so a lost one is replaced with `--replace`, which moves to the next generation and mints a new
token. The target must be an id no workflow has yet: an existing workflow is never modified, so it
could never be approved again. The command holds the engine's writer lock, so it is refused while
`serve` holds the home.

Nothing is admitted until the owner approves, by card, a new workflow whose only subscription
names that source at that generation:

```json
"subscribe": [{"event": "webhook.wake@1", "source": "webhook", "generation": 1}]
```

The card says the workflow may start many times and that the signal carries no data. Each admitted
event starts one run of it; the same event again is the same admission and starts nothing, and
other content under an id already admitted is a conflict, recorded. The event holds an id, the time
the sender says it happened and an empty payload, so a definition has no `event.payload`: a
workflow that needs data reads it with a tool its approved version may call. A `task` step is
allowed with literals, `now` or earlier step results; reading `event` is refused because the
signal carries no payload schema. A `202` says the event is stored with its run, never that the
run has finished.

`POST /api/v1/events` is served only on a loopback listener with no public origin; elsewhere it
answers `404` like an unmounted path, whatever is provisioned. It takes the source's own bearer
token alone: the server's read token and the owner's browser cookie are no credential there, and
that token opens no other route. The owner stops the source from the web
(`POST /api/v1/sources/webhook/stop`), and the stop is persisted: a restart never undoes it, and
after it the source acknowledges nothing, duplicates included, until a new provisioning at
a new generation, with its own token and its own approval. Runs already admitted go on to their
end. See [`API.md`](API.md) for the routes, bodies and status codes.

## Personas

A new home has the Coordinator alone: Budget, Ops and Shopper are set apart at its first `serve` (a
`<id>.deleted` marker with `never`, before `engine.db` exists), and the owner adds each in Personas.
A definition he wrote before that start stays. The Coordinator, those built-ins and every persona
the owner adds each run in their own
session service, over their own conversation database `data/personas/<persona>.db`, with their own
contract and tool ceiling.

A persona is added by writing `config/personas/<id>.md` in the same format; it is read at the next
start. `<id>` is a WithNav agent id (lowercase letters, digits, `-` and `_`, at most 64) that is
not a built-in persona's, not `assistant`, `mail-extraction`, `build` or `plan`, and not a name
nav reserves or maps to another agent (`explore`, `librarian`, `review`, `oracle`, `explorer`,
`vigie`, `lux`, `mousse`); the file must be a regular file, not a link. At most 16 personas run.
An added persona gets its own root, conversations, memory and task assignment
(`persona:<id>`), and is edited like the others. It may hold any tool a non-Coordinator persona
may hold: never the workflow tools nor the introspection group.

Each is an agent, defined by `config/personas/<persona>.md` in nav's agent file format (read by
the harness's own parser), which the owner edits by hand (applied at the next start) or from the
web app's editor (see below):

```markdown
---
description: Compares shopping choices
model: local/qwen          # optional, as for a nav agent
tools:
  ask: true                # a nav agent's tools map; only names set to true are granted
groups: [files]            # optional: native tool groups granted whole
mcp:                       # MCP tools granted by name
  - server: searxng
    tool: searxng_web_search
mcp_servers: [other]       # MCP servers granted whole, tools added later included
root: /absolute/folder     # optional
---
Help compare shopping choices using available information; ...
```

The body is the persona's contract, its sessions' first system message. `description`, `model`,
`mode` (primary only) and `access` mean what they mean for a nav agent. `tools` grants the native
tools set to `true`; `groups` grants every tool of a group (`files`, `agentic`, `displays`, `tasks`, `reminders`, and
for the Coordinator alone `workflows` and `introspection`), including tools a later version adds to it, while the
`tools` map never grows on its own; `web` (`fetch` alone), `shell` (`bash` alone), `memory`, `system`, and
the Coordinator's `delegation`, `missions` and `workflow_notes` are never granted whole, only by name;
`mcp` the MCP tools as server and original tool name pairs; `root` is the
folder its sessions work in, `<persona_roots>/<persona>` by default. The start is refused, naming
the file and the field, for an unknown header key, a malformed header, an empty body, a `.md` file
whose name cannot name a persona (see above), an invalid MCP pair, a tool name the harness's sessions are never offered (a typo)
or an engine tool outside `coordinator.md` (the editor's `intent` and `reveal` are such unknown
names: the harness never offers them to a persona's sessions), a granted tool no persona may hold
(`request_secret`, `project_group_add`, `project_group_remove`, `session_attach`,
`session_detach`), or a root that equals, contains or is
inside Bosco's configuration, data or definitions folder, one of WithNav's, another
persona's root, or whose written or resolved path lies under a folder holding a `.git` entry.
Mail extraction is not configurable: it is compiled and has no tool.

The owner can attach images and files to a message. An image is kept with the conversation and
shown to the model, which must declare `images`; the thread says which pictures an answer was given
without, and why. Any other file (text, PDF, spreadsheet) is written
in the persona's root under `pieces-jointes/<UTC date>/`, 20 MB at most, never replacing one, and
the message names its path: the persona reads it with its own file tools, so it needs `read`, and
opens only what those tools can read: `read` shows plain text and images, and the page says when a
file is neither and which granted tool might open it. When the root is outside `persona_roots`, the page asks once
per conversation before writing there. The files stay when the conversation is deleted. A file stored
for a message that did not go can be deleted from the page. An image over 3.9 MB is reduced in the
browser, which drops its metadata; a lighter one is sent as it is, metadata included.

The field above the conversation list searches the titles and the messages of every persona's
conversations, without case or accents.

A conversation is reached in its persona's root: moving a root leaves the persona's earlier
conversations in its database, but they are no longer listed or resumable.

### Editing a persona from the web app

`GET /api/v1/personas/<persona>/definition` and `PUT` on the same path (Owner class: the paired
browser only) read and save the definition file. The view shows the file path, its `revision`
(the SHA-256 of its bytes), the description, the role (the body: the contract), the model (the
definition's, `config.json`'s assignment for the agent, which wins and is not edited here, the
default agent's, and the one a new conversation gets), the access, the root (configured, default,
running), the native tools by group with each tool's availability and the reason it is
unavailable, the MCP grants per server with whether `persona-mcp.json` declares the server (its
URL is never shown), and `pending_restart`, the fields the file holds that the running host does
not apply yet. The models a definition may name are those of `GET .../models`.

A `PUT` carries every field and the revision it was made on: a file changed since (by another
save or by hand) answers `409 definition_changed`; an invalid field `422 definition_invalid`
naming it (`/model`, `/tools/<group>`, `/root`…). Either way the file and the running host are
unchanged. A saved file is written whole through a private sibling renamed over it; settings the
editor does not show (a tool set to `false`, a written `mode`) are kept, and a selection stays a
list of names unless the owner grants the group whole.

The description, role, model, access and native tools apply to the persona's new conversations
without a restart; a stopped conversation resumed later is rebuilt with the new role and tools but
keeps its own saved model; a conversation already running keeps everything it started with, and
its history. A revoked grant reaches every conversation's next action. The MCP
grants and the root apply at the next start: the answer's `applied`
lists the saved fields under `new_conversations` or `restart`.

The view's `auto_tasks` and a `PUT`'s optional `auto_tasks` (absent keeps it) are the persona's
automatic-task switch, written `auto_tasks: true` in its file and off when absent; it applies at
once, without a restart (see the board's two ways of running a task above). The optional
`auto_tasks_concurrent` and `auto_tasks_per_hour` fields override `per_persona` and `per_hour`.
Omitting a field in a `PUT` keeps its value; sending `null` restores inheritance.

The view's `memory` and a `PUT`'s optional `memory` (absent keeps it) are the persona's memory
switch, `memory:` in its file; when absent it is on for the four built-in personas and off for one
the owner added. On, the persona's new conversations (and resumed ones, and children) read its own
facts and the shared ones at the end of their first system message, in an `<owner_memory>` block
of at most 50 facts and 8000 characters, the owner's own entries first, then the latest; a
conversation already running keeps what it started with. The block is marked as information, never
a permission, and no permission decision reads it. Off, the facts stay and nothing reads them.
Facts are kept in WithNav's memory register (`data/withnav.db`) under a scope of their audience
(`assistant-persona:<id>`, or `assistant-shared` for every persona), never of a folder; no nav
session reads them.

Bosco also learns by itself. Every 30 seconds the host looks for a conversation whose last message
is 2 minutes old and holds words of the owner it has not read. One call of a model (the `learning`
layer's, else the persona's; no tool, at most 4000 tokens of answer) is given the owner's messages
and the persona's answers shortened, never a tool's result, and answers whether he is done and up to
three lessons, each quoting him. The host drops a lesson whose quote is in none of his messages
(spaces apart), or that looks like a key, a password, a card or an account number (11 digits or more,
or 8 beside « numéro de compte »); health, amounts and pasted texts rest on the model's instructions
alone. It keeps the others at once when he is done, else once the conversation has rested for 20
minutes, without another call, unless what is known changed since the call: the reading is then made
again, once. A lesson replaces only one for the same audience, and never an entry the owner wrote; one
that names an entry for another audience is refused whole, since it holds what that entry says.
Anything said meanwhile drops the held lessons and is read with the rest. Messages whose
lessons were kept are never read again (`learning_*` tables of `data/withnav.db`, copied by
backups). A failed reading is tried again after 5 minutes, 30 minutes and 2 hours, then given up;
`GET /api/v1/outages` lists it meanwhile. What was said before the first look, or while the learning
is off, is never read: switching it off ends the reading under way and drops what waited, and
switching it on notes the last event of each conversation, to read from there. The owner sees, corrects and forgets each lesson in the
conversation and on « Ce que Bosco sait de vous » (`#memoire`). Forgetting erases it with its quote and
its versions, so nothing of it is given to a model and, said again, it may be learned again; an older
backup still holds it. It also drops every lesson that waits, and what a reading under way brings if
its model was shown the entry: those conversations are read anew. Deleting a conversation keeps its
lessons and erases its quotes, in every version, and its links; it is noted before the history goes,
so a deletion cut short is finished at the next start, before any reading. The host says an erasing is
done only once the database is written anew and its journal emptied; else it answers `503`, and tries
again at each look.
`config/bosco.json`'s `memory` key, `{"learn", "read", "rest_minutes"}` (true, true and 20), holds
the two switches of that page, applied at once; `rest_minutes`, 1 to 1440, is set by hand and
followed at the next look. A release older than this one refuses to start on that key, which is
there only while a value differs from its default.

A persona granted `memory_remember {text}` (the `memory` group, by name only; no persona holds it
by default) writes one fact itself when the owner asks it to remember something in the owner's
own conversation. The call is refused in a conversation the owner does not attend (a delegated
turn, a scheduled mission) and, with `memory_off`, while the persona's memory switch is off at
the moment of the call. The fact goes to the calling persona's own scope (never one the model
names), with the register's provenance of an agent's draft nobody confirmed (`drafted_by` and
`source_actor` agent, the conversation's id as its session, never shown). An active fact of that
persona with exactly the same text is returned (`{"id", "text", "created": false, ...}`) instead
of a second one; once the owner removes it, it can be remembered again. Its next conversations
read it with the owner's facts.

An MCP server is granted by name or whole. The view's `mcp.servers[]` holds `granted` (the exact
names), `whole`, and `offered`: every tool the server offers now, granted or not, or `null` when
it cannot be reached. A `PUT`'s `mcp` is `[{"server", "whole"?, "tools"}]`; without `whole` a
server keeps its mode. By name (`mcp:` pairs in the file) a persona gets those tools only, even
if the list names every tool offered today: a tool the server adds later is not granted. Whole
(`mcp_servers: [<id>]`) grants every tool the server offers, later ones included. A server the
definition did not grant before must be declared in `persona-mcp.json`, and a newly named tool
must be one the server offers; a name already granted is kept even while the server is offline.
A grant's change applies at the next start; a removed tool is refused to the next conversation
at once.

`bash` (the `shell` group) and `fetch` (the `web` group) are granted by name, to no persona by
default. `bash` is a general shell: it starts in the persona's folder but is neither confined to
it nor a sandbox, and Python runs through it (`python3`). `fetch` reads one http(s) address,
local networks included. A persona calls both only in the owner's own conversations, through nav's permission
flow unchanged (rules, the Instinct layer's judgement, the owner's card when it asks); a card
for them is answered Allow once or Reject (Always is refused from the web app); read-only access
removes `bash`. An `agent` step of an approved workflow may list them too, without a question at run time
(see above). In a conversation, a command gets the host's `PATH`, `HOME`,
`LANG`, `TMPDIR`, `LC_*` and `XDG_*` only, never the rest of Bosco's environment (its
token, its provider keys); a command of a workflow's `agent` step gets the same.

Shipped skills, embedded in the binary, are written to `config/personas/<persona>/.agents/skills/`
at each start and validated for that exact content (`assistant` records the validation in
`data/withnav.db`; revoking it keeps it revoked): the Coordinator's `extension-authoring`,
`extension-meetings`, `display-authoring`, `workflow-authoring`,
`workflow-tasks`, `workflow-triggers`, `workflow-steps` and `persona-authoring`, and `python`
for every persona granted `bash` (written or removed when the
owner saves its definition). Granting `bash` does not grant `skill`: the persona lists and loads
`python` only when its definition also grants `skill` (Agentic).
Each persona's skill discovery reads only `config/personas/<persona>/` and its root: the start is
refused if a persona would see any other skill, if a root holds one, or if `config.json` sets
`skills.paths` to anything but an empty list (an empty folder there would take skills later).
Shopper can also use the search tool described above.

Every persona is granted the file tools `read`, `grep`, `glob`, `write` and `edit`, which work in
its root ("Dossier de travail" in the Tools panel). Each call is bound to the file or folder its
path resolves to before it is decided, and refused (a tool error, never a card) when that target
is a credential, lies in Bosco's configuration, definitions or data folders, in one of
WithNav's, or in the per-user folders of Bosco and of its earlier names (`assistant`,
`withnav-assistant`, `withnav-assistant-poc`), when a search would reach one of them, when a glob pattern climbs out
with `..` or an absolute path, when a write lands in a skill or agent folder (`.agents`,
`.claude`, `.opencode`, `.skills`), when a link in the path leads nowhere, or when the path
names another file by the time the call runs. Skills are read through `skill` only. In the
owner's conversation a file call outside the root goes to the usual decision (rules, permission
flow, the owner's card); a session the owner takes no part in stays in its root. The persona's
sessions have no scratch or temporary folder where a write would skip the decision.

Every engine tool call passes the permission flow: a read it does not find read-only, or a write
(task creation, workflow proposal) it does not find requested, waits on the owner's permission
card in the conversation. That card allows a write once only (so does a file write's card,
unless the file is in the persona's root: then Always stores one rule for that exact write of
that file, for that persona in that root only, and nothing wider): it offers no Always, and the
server refuses Always (which would store a rule) as well as the folder and session-configuration
answers (one approval in the harness, but named for a wider scope), so every later write the
flow does not allow asks again.
Allowing a workflow proposal never activates it: only the owner's Activer on its card in
Aujourd'hui does (`POST /api/v1/cards/{id}/answer`). From then on its triggers start it.

A pending workflow modification card also offers **Prévisualiser sur les derniers événements**
(`POST /api/v1/cards/{id}/preview`). The proposed version is replayed offline over the most recent
retained events that reached the workflow, in a private in-memory copy taken from one snapshot of
current tasks and memory, so the panel « Simulé sur l'état du <date> » lists each event in order
with what it would write, create or check. Nothing is activated, stored or sent: a step that would
call a tool, a model, a persona or a transform stops the preview before it (« non simulé »), an
`ask` step says it would ask, and each event's own time is the replay clock. When the candidate
starts on a clock or changes the trigger, the panel says it replays past events to test the
actions, not the new schedule or trigger. Only one preview runs at a time on a host; the preview
never replaces or blocks the card's approval. See [`API.md`](API.md) for the body and the refusal
codes.

What is per persona and what is not: the harness gives one service one composition (contract,
tool ceiling, agent roster) and one MCP manager for all its sessions, so each persona is its own
service; there is no per-session composition. A persona service starts only the declared MCP servers its grants
name (today the Shopper's `searxng`, offering only `searxng_web_search`), never
`config.json`'s `mcp`. The rest is shared: `config.json` (model
assignments, `default_agent`, which each roster names as an alias of the persona's own agent),
`data/withnav.db` (permission rules, skill validations and remembered facts) and the secrets vault. A persona keeps
any number of conversations, continued across restarts. It uses the model
`config.json` assigns to its agent (`coordinator`, `budget`, `ops`, `shopper`), else the
`assistant` agent's.

The owner's words reach a persona through the web host's conversations, and through the owner's
Telegram places when opted in (below: the private chat for the Coordinator, forum topics for their
personas). The proof-of-concept loop's work.db message queue, its web Ask and its topic-per-ask
Telegram routing were removed with it.

## Releases and their signature

`bosco --version` and `GET /api/v1/health/detail` (`release`) name the build: the release
version for a binary built by the release workflow from a tag (`BOSCO_RELEASE_VERSION`, set at
compile time), `dev` for any other build, which `--version` prints as `bosco <crate version>
(dev)`. A `dev` build is never offered updates. The release workflow verifies each signature with
`crates/assistant/release.pub` right after signing, so a tag signed with another key fails instead of publishing archives every installed copy would
refuse.

A tag `vX.Y.Z` publishes `bosco-X.Y.Z-<target>.tar.gz` (the `bosco` and
`bosco-n1-worker` binaries) for `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl`,
each with a minisign signature `.minisig` whose trusted comment is
`version:X.Y.Z target:<target> file:<archive>`. An archive is trusted only when its signature
verifies against the public key embedded at build time from `crates/assistant/release.pub`.

- **The public key** is `crates/assistant/release.pub` (the `minisign.pub` that `minisign -G` writes). A
  build whose file holds no key reports « no release key configured » and keeps updates disabled.
- **The secret key never enters the repository.** The owner keeps it, signs locally with
  `scripts/sign-bosco-release.sh`, and gives the release workflow its content and password as
  the repository secrets `ASSISTANT_MINISIGN_KEY` and `ASSISTANT_MINISIGN_PASSWORD`. A tagged
  release without them fails rather than publish an unsigned archive; manual and pull-request
  runs build unsigned archives and never publish.

### Updating from the web app

Administration › **Mises à jour** shows the release offered, its changelog (the release notes),
**Installer** and **Plus tard** (which hides the header's notice for that version only). Updates
are offered only when all of these hold; otherwise the screen says which one does not:

- a release build (never `dev`) with the owner's key in `release.pub`;
- `serve` runs under `bosco.service` (its cgroup), not from a terminal or tmux, where
  a release is installed and restarted by hand;
- the unit starts `<home>/bin/current/bosco`. `install-service` writes it that way and creates
  the launch pointer `<home>/bin/current` once, pointing at the folder of the binary that ran it;
  an older unit is reported with the exact `install-service --force` command to run once.

The host checks the GitHub Releases API of PixmaNts/withnav once a day and when the screen opens
(answers cached six hours): stable releases only, strictly newer, never a downgrade. Installing
starts `bosco update-apply` in a transient user unit (`systemd-run --user
--unit=bosco-update`), because a process of Bosco's own unit dies with it at
the restart. The helper writes each step to `data/update/status.json`, which the page follows:

1. downloads the archive (at most 256 MiB) and its `.minisig` for this target;
2. verifies the signature before extracting anything, and requires the signed trusted comment to
   name this version, this target and this archive;
3. extracts only `bosco` and `bosco-n1-worker` into `<home>/bin/<version>/` (an existing
   folder is never overwritten) and switches `bin/current` to it in one rename;
4. `systemctl --user restart bosco`, then waits up to 60 s for the health route to
   answer from the new binary (the unit's main process must run from that folder).

The helper's end is one line of its own journal (`journalctl --user -u bosco-update`), with both
versions: `update from 0.12.0 to 0.12.1 done`, or `… failed at <step>: <reason>` and what runs now.

The helper installs only a stable release strictly newer than its own, and downloads over HTTPS
only. If the restart fails or the new release never answers, the helper stops the unit, points
`bin/current` back, and restores `engine.db` from the copy the engine took before migrating it, only
when the new release did migrate and the unit is confirmed stopped. The copy is written beside the
database first (`engine.db.restoring`, synced) and renamed over it, so there is an `engine.db` at
every instant. The migrated database takes its write-ahead log in first, so it is whole until it is
replaced; it is kept as `engine.db.failed-update-<version>-<time>`, and a failure leaves it in
place. It then starts the previous release, renames the failed release folder
to `bin/<version>.failed-<time>` (so the same version can be retried) and reports what it put back
and where `bin/current` points. Previous release folders are kept; removing old ones is left to the
owner. A host that starts while the status shows a step but no helper runs (a reboot, a killed
helper) records the update as interrupted, and the screen offers the install again.

## Administration

Administration › Réglages also holds:

- **Conversations**: `permissions.review`, `compaction.writer` and `compaction.chunk_tokens` of
  `config/config.json`, read by each conversation when it is opened or resumed. Turning the review
  on or off asks for a confirmation. The `scratch_dirs` permission key and `goal_watch.notes` have no
  effect here: a persona writes in its own folder only, and no screen sets a conversation goal.
- **Sauvegardes automatiques** ([ADR 0040](../../docs/adr/0040-automatic-backups.md)): on by
  default, one backup a night at 03:00 in the owner's time zone, the 7 most recent kept; the page
  sets the hour, the number (1 to 30) and the switch, followed within a minute without a restart.
  Same code, folder, format and lock as « Sauvegarder maintenant »; their names start with
  `backup-auto-` and the page says « automatique ».
  - The rule: at most one per local date, at the chosen hour. When that hour has passed without a
    success since, because the host was off or the backups were turned on after it the same day, one
    is due now, about a minute after the start. So a host always off at 23:30 makes one each
    morning. A host on at 23:30 on a day that already made up for the evening before passes that
    hour over, and is back at 23:30 the next day. A date already served is never served again,
    whatever the clock or the zone do; a clock that jumped ahead and came back silences nothing. An hour
    that does not exist when the clocks change is when they change, one that exists twice is the
    first.
  - Once a new one is complete and its manifest read back, the oldest automatic ones beyond the
    number kept are deleted, in the order they were written. Nothing else in the folder ever is: to
    keep an automatic one for good, rename its folder (`backup-garde-1`). A failed one leaves
    no partial folder, deletes no older backup and is tried again an hour later, then every six hours while it keeps
    failing, and at the next chosen hour in any case. One cut off by a stop counts as
    a failure, and its remains go at the next attempt.
  - The page gives the last success, the next one, the last failure with its reason and the space
    used. Two failures in a row, or three days without a success, are told once on Telegram
    (`notify` on), until the next success. `health/detail` and `bosco health` give
    `last_automatic_backup`.
  - **They are on the same disk as the home and do not survive it**: copy the folder elsewhere by
    your own means, and the vault key apart from it.
  - `bosco.json` holds a `backups` key (`{"enabled", "at", "keep"}`) only while a value differs
    from its default. A release older than this one refuses to start on that key: before going back
    to it, put back 03:00, 7 and on in the page, or remove the key by hand. It lists the automatic
    backups among the others and deletes none on its own.
- **Sauvegarde**: writes a backup like `bosco backup`, one at a time, into `<home>/backups`
  (or `<data directory>-backups` beside the per-user data), lists and deletes them and gives the
  restore command. A persona folder outside `persona_roots` and symbolic links are not copied:
  the manifest, the page and the output of `backup` and `restore` name each as « Non inclus ».
  Each database is consistent; the backup as a whole is not one instant. The vault key is never in it, and no archive is sent to the browser. No persona
  file tool may touch that folder. A copy on the same disk does not survive the disk.
- **Fuseau horaire**: the owner's zone, `Europe/Paris` until one is chosen, stored as `timezone`
  in `config/bosco.json` and applied at once from the page (a hand edit applies at the next
  start). It governs quiet hours, the morning summary, "today" and due dates of tasks, the daily
  run cap, the times written on Telegram, and the zone the Coordinator proposes new schedules in.
  An approved schedule keeps the zone written in it; the page lists the enabled workflows whose
  zone differs. The `dates` functions of workflow expressions still read Europe/Paris. The morning
  summary goes at most once per local date: after a move west, a date already served is not served
  again; after a move east, a date already past the hour is served at once.

The screen **Administration** (web app, owner only) configures Bosco without editing a file
or restarting the service: provider connections, their keys, the models they serve, and which model
each role runs on.

- **One document, two files.** What the screen writes is stored in `engine.db`, under the settings
  revision, and materialised into `config/models.json` and `config/config.json` — the files the
  sessions already read. The database is the source of truth: an edit made by hand to one of those
  files is reported on the screen (`files_in_sync: false`) and replaced by the next save, never
  silently kept. A model's images, context window and limits reach the conversations already open on it
  at their next turn. Bosco's keys in `config.json` are replaced; every other key of that shared
  file is written back untouched.
- **First start adopts what exists.** A home configured by hand keeps every connection and every
  alias: the first `serve` reads both files, converts them, and stores them as the first revision.
  A file the runtime would refuse is not adopted, and is left exactly as it is.
- **What the screen cannot show, a save does not erase.** A connection's extra headers are listed by
  name only, and the fields of a model the form does not edit (parallel tool calls, the provider's
  thinking flag, a message bound, the reasoning-history mode, the bodies of the effort variants) are
  carried through untouched: saving from the page round-trips a catalogue instead of trimming it.
- **A connection is a base URL.** OmniRoute, OpenRouter, a local server: the base URL, an optional
  fallback environment variable, extra headers, two timeouts, and — for OmniRoute — the catalogue
  format that reports effort tiers. A model id is opaque, so `combo/claude-opus-5-5` through a proxy
  is an ordinary id. Nothing is substituted automatically when a model is unavailable.
- **Keys.** A key is entered once, written to the home's private `auth.json` (0600), and never
  returned, logged or audited: the screen only reports whether a connection's credential comes from
  that store, from an environment variable, or is missing. Rotating a key on the same connection
  takes effect at once. An edit that would send a usable credential (stored key or set environment
  variable) somewhere it was not sent before — a new base URL, another `api_key_env`, a new
  connection naming a variable already set — is refused until the owner ticks an explicit consent.
- **Roles and the decision models.** `default_agent`, `agents.<role>` and `layers.<layer>` are
  assigned from the same screen, and checked with the session runtime's own resolver before they
  are saved: an agent role on a `chat` model with a variant it offers, a layer on the API it needs,
  and a `default_agent` every persona's sessions know. The `instinct` layer decides permissions in
  conversations. The decision model of workflows is a separate setting (`workflow_decision`, a
  `systemone` model): a `decide` step proposed without a model gets it, and the approved version
  keeps it, so changing the setting never alters an approved workflow. Unset, the built-in default
  applies.
- **Refusals are total, and the files follow the database.** A save sends the whole document with
  the revision it read. A moved revision is a conflict with nothing written, and a document the
  runtime would refuse is refused with a diagnostic. Both files are prepared before either is
  replaced, put back if the database does not take the save, and repaired from the database at the
  next start if the host stopped in between. A model a persona's own definition or an approved
  workflow's decision step runs on cannot be removed, disabled or switched to another API. Files a
  home could not import are left as they are, the screen says why, and a save replacing them needs
  the owner's confirmation.

```
bosco serve                 # adopts the files on the first start, then serves the screen
```

- **Secrets.** Administration › Secrets stores a named secret (`[a-z0-9_]`, 1 to 40 characters;
  a value up to 4 096 bytes) in the encrypted vault `config/secrets.vault` (mode 0600, written
  atomically) and never shows it again: the list gives names and when each was set. Every value
  is sealed with ChaCha20-Poly1305 under one random 32-byte key, a fresh random nonce per
  encryption and associated data binding the length-prefixed name and key id, plus a sealed
  key-check value that tells a missing key (`locked:key_missing`) from a wrong one
  (`locked:key_wrong`). The key is read from `$CREDENTIALS_DIRECTORY/vault-key` when present
  (systemd encrypted credential), else the file named by `BOSCO_VAULT_KEY_FILE`, else
  `~/.config/bosco/vault.key`; it must be a regular 32-byte file in an owner-only mode
  (0400 or 0600; systemd delivers credentials 0400), owned by the service's user and outside
  Bosco home backups copy (any other permission, owner or an in-home path is refused, naming
  the path, never the bytes). `bosco vault init` creates
  that key (never overwriting) and an empty vault, or migrates an earlier `config/secrets.json`:
  each value is encrypted, the vault is written atomically, re-read and every value decrypted and
  compared, and only then is `secrets.json` deleted (a failure keeps it and is reported).
  `bosco vault status` prints the state and key path. While the vault is locked the host
  still starts, reads and writes of values refuse, names and set times stay listed, the screen
  shows « Coffre : déverrouillé » or « verrouillé : clé absente » / « clé incorrecte » and
  disables edits, and storing or deleting a secret answers `409 vault_locked`. A configuration
  names a secret instead of holding it: `{secret:NAME}` wherever `persona-mcp.json` accepts
  `{env:NAME}`, and the Telegram bot token is read from the credential `telegram-bot-token`,
  then `BOSCO_TELEGRAM_BOT_TOKEN`, then the vault secret `telegram_bot_token`; a missing or
  unreadable secret refuses what names it, naming the secret and (while locked) the vault, never
  a value. Service credentials delivered by systemd (`$CREDENTIALS_DIRECTORY`: the vault key,
  `host-token`, `telegram-bot-token`, and one per provider `api_key_env`) must be regular files
  owned by the service's user in an owner-only mode (0400 or 0600); one trailing newline is
  trimmed and values are never logged. A credential wins over the environment variable of the
  same name. The Coordinator never asks for a secret in the conversation; it points to this
  screen. Provider keys stored in `config/auth.json` and launcher files are not in the vault
  yet; the plaintext `vault.key` stays until its owner seals it and deletes it.
- **Telegram and limits.** The same screen edits `config/telegram.json`'s quiet hours, notifications
  (on/off and per hour), `web_url` and digest time, and `config/bosco.json`'s automatic-task
  bounds (`GET`/`PUT /api/v1/admin/settings`, with a revision). Both files stay hand-editable; a
  change applies at the next start, and the screen says so. Without `telegram.json` these fields
  wait for the channel to be set up, on the same screen.
- **Telegram setup.** « Configurer Telegram » (Réglages) stores the bot token, creates and edits
  `config/telegram.json` (owner, private chat, forum topics and their personas), tests the token
  with `getMe` without sending anything, turns the channel off and on and removes the stored
  token. While the channel is stopped, « Détecter » lists who wrote to the bot so the owner can
  pick himself, and marks the private chat that sent the code the page shows; names are whatever
  their senders chose, and nobody is taken as owner without that choice and a save. The channel is started
  by `serve` only, so every change here needs a restart, which the screen says.
- **Retention.** The detail of a run finished more than 30 days ago is erased for good, at start
  and once a day: event contents, step inputs and results, tool and model answers. Kept: the run's
  line (marked erased), its path, token counts and declared outputs, its cards, and what refuses a
  duplicate event or a second send. A run still going, waiting, in doubt or tied to an open task is
  never touched. The same screen changes the duration (1 to 3650 days) or turns it off
  (`GET`/`PUT /api/v1/admin/retention`), and asks first when a shorter one erases runs at once.
  A machine whose date jumps (a dead battery, no NTP yet) erases nothing: the purge is suspended
  until its date has stayed consistent for 24 hours of running, or the owner confirms it there.
  An older release refuses a database this version upgraded (schema 32): going back means putting
  back the `engine.db.pre-migration-31-to-32.db` copy made by the upgrade, and losing what
  happened since. Backups, and the `engine.db.pre-migration-*.db` copies an upgrade leaves, keep what they held.
  See [ADR 0035](../../docs/adr/0035-run-retention.md).

### Droits: what was allowed, and taking it back

Administration › **Droits** lists what you allowed beyond the personas' definitions: the rules an
« Toujours » answer saved (exact tool and pattern, who it reaches, when and how, last recorded
use), the MCP and native tools an approved workflow's steps may call, and the personas allowed to execute a
workflow. **Retirer** asks for a confirmation that says what will stop working, and applies at the
next call, without a restart. A call already sent is not undone.

A workflow's right withdrawn here comes back only by your own decision: when a new version or a
rollback of that workflow needs it, its card names the right and the date you withdrew it, and
approving the card gives it back to that version. Runs still pinned to an older version stay
refused. A right withdrawn after you read a card makes that approval refused: read it again. The
screen itself never adds or widens a right; deny and ask rules are therefore not listed. A persona's own tools are edited on its page.

## Telegram

Off by default: without `config/telegram.json`, `bosco serve` never contacts Telegram, and with
`"enabled": false` in it neither does `serve` (the other settings, quiet hours included, still
apply). The file can be set up from Administration (Réglages, « Configurer Telegram ») or by hand;
only the connection test and detection of that screen call Telegram without the channel. It
names the owner and where they write: their private chat with the bot, a forum supergroup, or both.
Every field but `owner_user_id` is optional, though one of `chat_id` and `forum` is required:

```json
{
  "owner_user_id": 123456789,
  "chat_id": 123456789,
  "forum": {
    "chat_id": -1001234567890,
    "topics": {"3": "budget", "5": "ops", "7": "shopper"}
  },
  "notify": {"enabled": true, "max_per_hour": 6},
  "web_url": "https://bosco.example",
  "quiet_start": "22:00", "quiet_end": "08:00", "digest_at": "08:00",
  "enabled": true
}
```

- `enabled`: `false` keeps the file and stops the channel; absent means `true`. **Before rolling
  back to an older release**, turn the channel on again (or remove `"enabled"` from the file): a
  release without this field refuses the file, and `serve` does not start at all, not only the
  channel.
- `owner_user_id`: the owner's numeric Telegram user id, positive.
- `chat_id`: the private chat with the bot, which is the Coordinator's. It equals `owner_user_id`
  (a private chat's id is the user's id). The first version's file, these two fields alone, still
  works as it was.
- `forum.chat_id`: the forum supergroup's id, a negative number (`-100…`); the bot must be in it
  (an administrator, or with privacy mode off, to read the topics' messages). `forum.topics` maps a
  topic's id (a whole number above 1, the number in the topic's link) to the id of the persona it
  talks to: a built-in one or one the owner added. A persona this host does not run (or mail
  extraction) is refused at start, naming the topic and the personas that run. The General topic
  has no id of its own and is always the Coordinator's; it need not be listed.
- `notify`: notifications to the owner's private chat, off unless `"enabled": true`.
  `max_per_hour` (1 to 60, default 6) bounds the messages per hour. (A task's answer is sent only
  for a task that asked for it, see below; the former `results` switch is refused.)
- `web_url`: the web app's address (`http` or `https`, no query or fragment, at most 200
  characters), optional; when set,
  a task's notification ends with a link to its page (`<web_url>/#taches/<task id>`).
- `quiet_start`, `quiet_end` (`HH:MM` in the owner's time zone, default 22:00 and 08:00, start included, end
  excluded): during quiet hours automatic messages (notifications, results, the digest) and
  non-urgent questions are sent at once but **silently** (Telegram's `disable_notification`); urgent
  questions still notify; replies to the owner's own messages are unchanged; nothing is held. The
  engine's question deadline uses the same hours (a non-urgent question asked during quiet hours
  expires one hour after they end).
- `digest_at` (`HH:MM`, default 08:00, or `null` for none): once per local date, in the owner's time zone, at that time the
  private chat gets a digest built from Bosco's data, without a model: tasks done and
  blocked since the previous digest (up to five titles each), decisions awaiting the owner, open
  problems (failure episodes, unknown-outcome groups, runs that do not move, workflows disabled),
  automatic tasks started, or « Rien à signaler depuis hier. ». The first digest after notifications
  or the digest are switched on only records where things stand (tasks keep no end time, so it
  cannot tell what ended since yesterday); the next ones report the differences. Each list holds
  at most five lines (« … et <n> autres »), and the whole digest fits one message. Automatic
  private messages (notifications, results, the digest) need `chat_id`; a forum-only file sends
  none. Titles only, never results or data;
  a time missed while the host was down is caught up the same day, a whole missed day is not sent
  late. It does not count against `max_per_hour`.

Nothing else may be in the file. With the file and no token `serve` starts without the channel and
says so, and the bot
token comes from the systemd credential `telegram-bot-token`, then `BOSCO_TELEGRAM_BOT_TOKEN`,
then the named secret `telegram_bot_token` (Administration › Réglages or Secrets), never from
`telegram.json`.
Keeping the token outside the vault lets the channel still tell the owner while the vault is
locked. For a test's local fake Bot API,
`BOSCO_TELEGRAM_API` replaces the Bot API address; only a loopback `http` address
(`http://127.0.0.1[:<port>]` or `http://[::1][:<port>]`, port 80 when omitted) is accepted,
anything else refuses to start. While `serve` runs, it
long-polls the Bot API and answers only the owner: a message counts when it comes from that
user, in the private chat or in the forum, written by a person (not a bot, not forwarded, not
through a bot). Anything else (another user, another chat, a topic the file does not declare) is
ignored without an answer. Text only.

A question of a workflow (an `ask` step) is sent to the private chat, or to General without one, with one
button per option and « Refuser ». It is answered once, on Telegram or on the page, and only the owner's
press counts. What the step asks about is drawn as a quotation, as text, named facts or a table, never as
Bosco's own words. A workflow or source proposal and a persona's permission card are answered on the page only.

The owner's message goes to the persona of the place it was written in (the Coordinator in the
private chat and in General, the topic's persona in a topic) exactly as from the web app: same
service, grants, permission flow and owner source. Each place keeps one active conversation of its
own, started by its first message there and continued by the next ones, across restarts. `/new`
stops the one of the place it is sent in and starts afresh at the next message there; the others
go on. A stopped conversation stays in the web app's conversation list of its persona, where it
can be resumed and continued, never again from Telegram. The active ones are listed there too. A
topic pointed at another persona later starts a new conversation.

A turn runs beside the polling, so a long one never stops other messages from being read. A
message that cannot be delivered is answered with why: while the place's conversation waits on a
permission card or a question, the chat says to open it in the web app and approve or refuse
there (no Telegram text answers a card); while its earlier turn still runs, the chat says so. A
turn not done within 5 minutes is said to be still working, its answer then in the web app. Long
answers come in parts of at most 4000 characters. When the Bot API answers 429 to an answer, it is
sent again after the wait the API names, and when no connection can be made, after 5 seconds; three
attempts at most. A wait over 30 seconds, the third failure, or a connection cut once the request
left drops the answer (logged, without its text) and never runs the turn again.

With `notify` on, the owner's private chat is told about problems, one line per problem rather
than per run. Failed and timed-out runs are grouped per workflow and cause into episodes, read in
the order runs finished (a cursor kept in `data/telegram-state.json`): the first failure opens the
episode (`<workflow> : <n> exécution(s) en échec depuis <HH:MM> (<cause>)`, causes « service
extérieur indisponible », « délai dépassé », « échec »), a reminder with the new count comes at
most every 6 hours while it lasts, and the workflow's next success closes it with `<workflow>
fonctionne de nouveau`; a line the hourly budget holds back is sent later with the current count.
An HTTP source that is on and fails three checks in a row is told once
(`<source> : lecture impossible depuis le <JJ/MM> à <HH:MM> (<reason in words>)`), again only after
a check that succeeded or a new approved version; its return is not announced. Aujourd'hui shows it
as long as it lasts, with the workflows whose last run met an outside service that did not answer
(`GET /api/v1/outages`).
It is also told when a workflow is disabled after three failures (`<workflow> désactivé après
trois échecs`, with the incident's link when `web_url` is set), when the webhook source is stopped
(once per stop), when two nightly backups fail in a row or none succeeds for three days (one line,
`Sauvegardes automatiques : …`, with the reason, until the next success; the silence is told once it
was seen for an hour, so a host just started says nothing), when a run stays `running` with its claim expired for more than 5 minutes
(`<workflow> : une exécution n'avance plus depuis <HH:MM>`, also marked « n'avance plus » in the
runs list), when tool calls of a workflow end with an unknown outcome (one line per workflow, `<workflow> :
<n> appel(s) d'outil à l'issue inconnue depuis <HH:MM>`, a reminder after 6 hours while unresolved;
an MCP server that refuses the connection counts instead as unavailable, so the run fails and joins
the failure episode), and when
a task the board started ends
(`<persona> finished: <title> (<state>); see the task in the web app.`, its title clipped to 80
characters, never its result or data; with `web_url`, the line ends with the task's link instead).
A task whose result the owner asked for (the Coordinator's `task_create` with `send_result`,
set only on the owner's own words, or a workflow's `task.create` with `"send_result":
"telegram"`, shown on the approval card) that ended `done` with a text answer sends, whoever
started it, a message of its own instead of the line: `<persona> — <title>`, the answer (control characters removed except line
breaks, clipped to 1 500 characters, then « … (suite dans l'application) »), and the task's link
or « voir la fiche dans l'application (<task id>) »; each such message counts against
`max_per_hour`, and results wait their turn when the hour's budget is spent. An attempt started by the board is recorded in the task's
evidence as `start:board:<lock generation>`, so a later manual start of the same task is never
announced; these lines are found among the last 50 ended board-started tasks, by creation. A
problem or incident line holds ids, causes, counts and times, never message text, note text or
any data; a
task line holds the task's title, which a workflow may have built from an event (a note's text),
and nothing else from the task. The events found at a poll go in one message of at most 10 alerts
(more are counted in one more line, `and <n> more: see the web app.`, and not sent again: Aujourd'hui
lists every workflow and source that is down now); once `max_per_hour` messages went out within the hour, new
events wait and go together in the next one allowed, but for a source that works again meanwhile. Delivery is best effort and at most once: an
event is marked announced before the message is sent, and unmarked only when the message never
left (no connection, or a 429), so that a send cut midway or refused loses it; while Telegram
cannot be reached nothing is announced; what had already
failed or ended when notifications were first switched on is never announced; an ended task
beyond its scan window (the last 50 board-started tasks) may be missed.

Each update is marked read in `data/telegram-state.json` before it is handled, so none is
handled twice, a restart included; a message older than 10 minutes when read is not answered (and
gets no reply, so a long outage is never followed by a burst). Use a bot dedicated to
Bosco: its first start (no state file yet) confirms the whole pending queue through its latest
update (`getUpdates` with `offset: -1`) and answers none of it, so whatever was sent to the bot
before is dropped, never replayed. The state records which bot its offset counts for (the number
before `:` in the token): another bot's token starts the same way. The channel polls only once `serve`'s listener is bound. The
token is never written, logged or put in an error message. No voice, photo or file yet: such a message is
ignored.
