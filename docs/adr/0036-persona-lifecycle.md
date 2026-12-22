---
title: "A deleted persona disappears at once and is erased at the next start"
date: 2026-12-22
status: accepted
scope: "WithNav Assistant: pausing, naming and deleting personas"
---

# A deleted persona disappears at once and is erased at the next start

The owner decided that deleting a persona erases its conversations, memory and files after an
explicit confirmation. A persona's session service keeps its conversation database open until the
process ends: closing its sessions does not close the connections. Erasing the file live would
remove a database still in use.

## Decision

- **Two halves.** The confirmation writes `<personas_dir>/<id>.deleted`, takes the persona out of
  the definitions in effect, gives its open tasks to the owner, revokes its rights and closes its
  sessions. The next start erases its data before any persona is served, the definition last.
- **The marker decides.** A persona with a marker is never served, so an interruption cannot leave
  half a persona. Each erasing step can be repeated; a failure is kept in the marker, shown on the
  page and tried again. For a built-in persona the marker stays, or it would be written again.
- **Only the folder the assistant made is erased**, `<persona_roots>/<id>`, checked when shown and
  again before erasing. Anything unusual about it keeps it.
- **The id is an identity.** It names the folder, the database, tasks, rights, workflows and
  Telegram topics. Renaming changes a displayed name only.
- **A pause uses the engine's existing persona state.** Work waits rather than being lost: events
  are held and released, one-shot missions are put off, recurring ones skip what they missed.

## Consequences

Data stays on disk between the confirmation and the restart, and the page says so. Remembered facts
are append-only in the register; the erasure lifts that guard for the persona's rows alone, in one
transaction. Runs already queued or claimed at the pause are not held: they fail at their next
model or tool step, because the engine's claim does not look at the persona for them.
