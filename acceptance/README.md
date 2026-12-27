# Acceptance journeys of Bosco

Scripts that run the built `bosco` the way its owner does: commands, HTTP, a real browser, and
fakes of Telegram, the model provider, an identity provider and an MCP server on loopback. No real model or bot is called.

## Run

```sh
(cd acceptance && npm ci)     # once, for the browser checks
python3 acceptance/run.py --bosco <path to bosco> [--no-skip] [journey ...]
```

`bosco-n1-worker` must be beside the binary. Python 3.10 or later, Linux, and `openssl` for the
proxy's certificate and the identity provider's signatures in `sign_in`. The browser is
`WITHNAV_TEST_BROWSER`, else the first Chromium or Chrome on `PATH`; it is never downloaded.

One line per check:

| Line | Means | Exit code |
| --- | --- | --- |
| `PASS` | the effect was seen | 0 |
| `FAIL` | it was not; the reason follows | 1 |
| `KNOWN` | a described defect of the product, still there | 0 |
| `SKIP` | not checked (no browser, no `npm ci`), with the reason | 0 |

A `SKIP` proves nothing: `--no-skip` makes one fail the run, and a release uses it. A failed journey keeps
its folder and prints its path: the homes, the server logs, `fakes.json` (what the fakes received),
the screenshots. Folders go under `TMPDIR`. Exit code 2: the binary or its worker is missing.

## What each journey proves

| Journey | Proves | Does not prove |
| --- | --- | --- |
| `first_run` (about 15 s) | `serve` refuses to start without a token; a printed link pairs one browser, once, and lands on the first-start screen; the six main screens of a home with a few tasks open at 360 and 1280 px without a horizontal scroll bar, an unexpected alert or a console error; the configured model notice is shown | filling in the first-start screen, sending a message from the page, the systemd service, a phone's own browser |
| `sign_in` (about 30 s) | with the password off a new browser is asked for a link; a connected browser turns it on, another signs in, a wrong one is refused, a link of the terminal replaces a forgotten one and disconnects the others; an identity provider is set up with « Vérifier », an identity linked and signed in with, another refused, with no code or state left in the address bar; with the provider stopped the password and a link still sign in, and Bosco still starts; through an HTTPS proxy a browser pairs, saves a change and signs in, the list of devices shows the address the proxy gives, a conversation streams while its turn waits, and the plain address offers no password; a restore disconnects the browsers and keeps the password and the linked identity; with authentication off the terminal and the page warn, another `Host` name is refused, and turning it back on keeps the earlier browser | a real provider such as Authelia (the fake is the journey's own, over plain HTTP, one identity token shape), a provider behind HTTPS or a proxy, a bad token, turning the provider off or linking another identity, the vault and its key on another machine, Caddy, Nginx or Traefik (the proxy is the journey's own, on one machine with a certificate nothing checks in the browser), a proxy that is not trusted, the slowing of repeated failures, the ten minutes running out, `install-service`, the `authentication` line of `bosco.json` |
| `two_mornings` (about 3 min) | a workflow approved on its proposal runs on schedule, calls an MCP tool, shapes and judges what it got, asks on Telegram **with the right shown in the proposal**, obeys the owner's button and no one else's; a persona does the resulting task and its answer is sent; after a restart only the new offer is asked about; a task stops at a tool the owner did not allow; nothing is sent twice | real Telegram, a real model's judgement, days between runs (each morning is one minute), a question left unanswered until its deadline |
| `backup_restore` (about 2 min) | a workflow without the Telegram right leaves its question on Today and sends nothing; another with the right asks on Telegram; a backup taken while Bosco runs restores into a new home that `health` finds sound; the run waiting for an answer and the schedule passed since are not done again; nothing is sent to Telegram again; new work runs | automatic nightly backups, the secrets vault and its key, a restore on another machine or release |
| `kept_answer` (about 10 s) | an answer the model draws from a reading asks no permission, shows in a real browser at 360 and 1280 px, opens the box to keep it, is kept without the model's sentence, shows on « Actualiser » what changed since without a model call, and gets a page in the mobile bar | a question asked again at its hour, an outside tool, Telegram's text, a real model's choice to draw |
| `own_page` (about 90 s) | an app proposal is approved, its own page works in a browser and its updated version replaces it; isolation and fallback are exercised against the hostile fixture | real app authors, every browser's isolation guarantees |
| `app_trial` | an app trial asks before contacting a new site; refusal leaves it untouched and the proposal says so; one-time approval permits the read and shows it in the proposal | a real model authoring the app, a real outside site |

`two_mornings` is slow because a cron fires once a minute at most.

## Add one

1. Write `journeys/<name>.py` with `run(report, world)` and add its name to `JOURNEYS` in `run.py`.
2. `world` gives the folder, the environment and the processes: `Bosco(world, "home", env)`
   starts, pairs, asks and stops; `world.fake(...)` registers a fake from `harness/`.
   Whatever `world` started is stopped at the end, whatever happens.
3. Assert what a user would see: a message the bot received, a call the MCP server got, an answer of
   a public route, an exit code. Do not read `engine.db`; if a step must write in it, say why there.
4. Never sleep: `report.wait` reads again until a condition holds or its deadline passes. To show that
   something does **not** happen, wait for later work to finish first, then look.
5. Break an expectation on purpose and see the `FAIL` before you trust the `PASS`.
6. If the product is wrong, keep the check with `report.known_failure` and a sentence describing the
   behaviour.

Browser steps go in `browser/page.cjs` as a new scenario, called with `drive` from `harness/browser.py`.

The website's screenshots use the same harness (`site/screenshots/README.md`).
