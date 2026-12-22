# A paired browser can add and disconnect others

Status: accepted (owner, 2026-12-22: every feature must be configurable from the page).

## Context

Only `assistant pair`, in a terminal on the machine, minted a pairing link, on purpose: no request
could give access to a new browser. The owner had to open a terminal to add his phone, and could
revoke either the browser in front of him or all of them.

## Decision

- **An Owner route mints the same code** as the command: single use, five minutes, sixteen pending.
  It needs the paired cookie, the request header and the origin. The read-only bearer cannot use it.
- **Every change checks the caller's session again in its own transaction**, so a browser being
  disconnected cannot leave a link behind. A link lives no longer than the browser that minted it,
  however that browser ends; disconnecting all the others cancels every pending link. A browser's
  links never take the place of a code printed by the command.
- **What is new lives in new tables** of `browser.db`. Release 0.10.1 inserts into the old ones
  without naming columns: one more column would stop it from pairing after a rollback.
- **A browser is named with our words**, looked up in its description, which is not stored.
- **An open stream checks its session**, and holds its events until the answer, when it opens,
  when the page revokes one, and every five seconds for a revocation made by another process.

## Consequences

A request already admitted when its browser is revoked may finish; the next one is refused.

A stolen cookie can now pair another browser that outlives it. The list shows that browser, and
« Déconnecter tous les autres » removes it. A link opened from a loopback address works on this
machine only; the page says so.
