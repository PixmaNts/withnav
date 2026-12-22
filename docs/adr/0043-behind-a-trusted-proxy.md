# The host believes a proxy only when the owner named it

Status: accepted (owner, 2026-12-22: the assistant must be deployable behind a proxy).

## Context

`serve --public-origin` allowed an HTTPS proxy in front of the host, but `install-service` could not
set it: the owner edited the unit by hand, and lost the edit at the next `--force`. Behind the proxy,
every browser had the proxy's address and they all shared one request budget. A wrong address gave a
bare `403 origin`. With Nginx's defaults, a conversation stream did not even begin on the browser
(probed with Nginx 1.27.5: no response header after 60 seconds).

## Decision

- **Two settings**, `public_origin` and `trusted_proxies`, under `public_access` in
  `config/assistant.json`, written by the page and read at start. That file refuses unknown keys, so
  the key exists only while something is set, as for the backups ([0040](0040-automatic-backups.md)).
- **The command line wins, each option on its own.** A wrong public address locks the page out, so the
  way back cannot depend on the page. For the same reason a wrong value in the file is refused by
  `serve` alone, not by the commands that repair it, and an option replaces it without reading it.
- **`install-service --force` keeps the options of the unit it replaces**, those written by hand
  included. `--from-settings` drops them: otherwise the page could never take over again.
- **Forwarded headers are read only from a trusted address**, by one function whose result goes with
  the request. The list is walked from the right, past trusted addresses; what cannot be read stops
  the walk at the last proxy known. A range that covers every address is refused.
- **`X-Forwarded-For` and `Forwarded` must agree.** Nginx, Caddy and Traefik write the first and pass
  the second as the client sent it; others do the reverse. The host does not know which one its proxy
  writes, so when they name different clients neither is believed and the proxy's address counts.
- **The scheme** a trusted proxy gives only marks the session cookie `Secure`.
- **No header signs anyone in**, from any address. A proxy that authenticates protects the page in
  addition to pairing, never instead of it.
- **The refusal names the setting** and the address received, not the one expected: the pairing route
  answers anyone.
- **Event streams** carry `X-Accel-Buffering: no` and `Cache-Control: no-store, no-transform`. The
  comment sent every 15 seconds is well under the 60 seconds after which Nginx cuts a silent answer.
- **The webhook route stays closed** when a public address is set, from the file as from the command
  line. The page says so beside the address.

## Considered options

- *Trust the loopback address by default.* Any program of the machine could then choose its address.
- *Prefer one of the two headers.* A client could write the other proxy family's header and take
  someone else's budget.
- *Apply a new address without a restart.* The owner would lose the page in the middle of the change;
  the restart leaves the time to note the command that comes back.

## Consequences

- A client that sends a contradictory header is counted at the proxy's address, with the others that
  do: it gets a second budget, shared by them, and never someone else's.
- A public address without a trusted proxy still works as before, all browsers sharing one budget;
  `serve` and the page warn.
- An older release refuses `public_access` in the file and `--trusted-proxy` in the unit. Both are
  removed before going back.
- The list of devices still shows no address: it is not stored.
