# One WithNav server owns the data directory, and every client joins it

Date: 2026-12-22

Status: Accepted — in service since 0.8.4 (2026-11-24). Supersedes
[ADR 0006](0006-one-process-two-channels.md). This record was written afterwards, from the code, the
changelog and ADR 0006. Where no reason was written at the time, it says so.

## Context

In ADR 0006, the process launched by VS Code hosted everything, and the terminal client started its own
private server. A conversation was therefore live in one client only. ADR 0006 called itself
"deliberately revisitable": it named a separate daemon, with the Language Server reduced to a relay, as
the better shape once several editors or a terminal must share one navigator.

## Decision

- **One owner per database.** `nav serve` is the only process that opens `withnav.db`. It takes the
  exclusive lock `withnav.db.owner.lock` before it opens anything and holds it for its whole life. The
  lock follows the real path of the database, so a data directory reached through a symbolic link finds
  the same owner. A database file that is itself a symbolic link is refused.
- **Every client joins it.** The editor (`nav lsp`), `nav tui`, `nav web`, `nav run` and
  `nav permissions` look for the owner and start it in the background when there is none. `nav doctor`
  only looks. `nav tui --url` connects to a given server instead. No client opens the database.
- **Two channels, one process.** The conversation stays on HTTP and SSE. The editor's Language Server
  connection reaches the same server through `GET /v1/lsp`, and `nav lsp` is only the bridge from stdio.
- **The server outlives its clients.** Quitting a client only disconnects it. The server stops on
  `nav serve stop` (refused while a turn runs or waits for an authorisation, unless `--force`), on a termination signal, or when its
  lock file is deleted (on Unix, also when it is replaced). In that last case the data directory was removed or moved, and no
  client could find the server any more.
- **Loopback and a token, always.** The server listens on `127.0.0.1` only. It writes its port and a new
  random token to `server/owner.json` in the data directory, readable by the user only. Before it sends
  the token, a client asks the server to prove that it holds it (`GET /v1/hello`).
- **A browser never gets that token.** `nav web` opens a single-use pairing code, which the page trades
  for its own credential of 12 hours. That credential cannot stop the server, pair another browser or
  open the editor's channel.
- **A client refuses a server that does not match**: another protocol, another WithNav build, another
  configuration directory, or another catalogue than the one given with `--models`. It names
  `nav serve stop` and never replaces a live server. One exception, after an update: the VS Code
  extension asks a server of an older version to stop, unforced, before it starts `nav lsp`.

The code is in `src/server/owner.rs` (lock, record, proof), `src/app/connect.rs` (find, check, start) and
`src/app/serve.rs` (the life of the owner).

## Considered options

No list of options was written when the decision was taken. ADR 0006 records the two shapes that were
known: a server in each client, which it chose, and the shared daemon, which it kept for later.

No written reason was found for two choices: that the server never stops by itself when it is idle, and
that a client refuses any other build rather than only another protocol.

## Consequences

- A conversation started in the editor is live in the terminal and the browser, and the reverse. Several
  editors share one server, and closing one leaves the others working.
- After an update, the running server must be stopped once: a client of another build refuses to join it.
- One process now carries every conversation. Stopping it by force ends the turns running
  in all clients.
- A new command must not open the database or start a server of its own. What it reads or changes there
  is a route of the server.
- WithNav versions before 0.8.4 do not know the owner lock. The server refuses to start while one of them
  still holds the database, but an old version started later is not stopped by the lock.
- The assistant is not concerned: it is another product, with its own server and its own directories.
