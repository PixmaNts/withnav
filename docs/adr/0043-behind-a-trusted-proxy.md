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
- **`install-service --force` keeps the options of the unit it replaces**, the listen address and those
  written by hand included. They are read as systemd reads them: spaces around `=`, quotes, escapes,
  continued lines. What the unit alone does not tell (a variable, a specifier, a shell, an option unknown
  here) refuses the replacement and names the options to give: a public address dropped or altered in
  silence locks the owner out. `--from-settings` drops both settings: otherwise the page could never take
  over again.
- **Forwarded headers are read only from a trusted address**, by one function whose result goes with
  the request. The list is walked from the right, past trusted addresses; what cannot be read stops
  the walk at the last proxy known, and never hides what a proxy added after it. A range that covers every address is refused.
- **`Forwarded` is never read.** Caddy and Traefik write `X-Forwarded-For` and `X-Forwarded-Proto` by
  themselves, Nginx when told to, and all three pass on the `Forwarded` their client sent. Reading it
  would let that client choose its address. A proxy that writes only `Forwarded` must be told to write the
  other two.
- **The scheme** a trusted proxy gives, the last value of `X-Forwarded-Proto`, marks the session cookie
  `Secure` and decides whether a password may be used ([0042](0042-optional-password-login.md)).
- **The list of devices keeps two addresses** for each browser: the one it was opened from and the one last
  seen, written at most every five minutes, with the date of the last use. They are the owner's own, help
  him recognise a browser that is not his, and are erased with the session. Backups hold them; a restore
  erases them.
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
- *Read `Forwarded` as well, and believe neither when the two differ.* Tried first: a client could still
  make its proxy's own word unreadable, and be counted with others at the proxy's address.
- *Apply a new address without a restart.* The owner would lose the page in the middle of the change;
  the restart leaves the time to note the command that comes back.

## Consequences

- A public address without a trusted proxy still works as before, all browsers sharing one budget;
  `serve` and the page warn.
- An older release refuses `public_access` in the file and `--trusted-proxy` in the unit. Both are
  removed before going back.
