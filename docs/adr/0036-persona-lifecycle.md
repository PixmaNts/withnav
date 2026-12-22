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
  the definitions in effect, gives its open tasks to the owner, revokes its rights, moves its
  definition aside and closes its sessions. The next start erases its data before any persona is
  served, the definition last.
- **The marker withholds, the engine confirms.** A persona with a marker is never served, so an
  interruption cannot leave half a persona. But a file can be forged, or come with a backup: data is
  erased only when `engine.db` holds the record of that very deletion, written in the transaction
  that let the persona go. The record names the database file (path, inode, creation time), so a
  restored home, whose copy says the same, does not match. An unmatched marker is reported and the
  owner keeps the persona. Each erasing step can be repeated; a failure is kept in the marker, shown
  and tried again. For a built-in persona the marker stays, or it would be written again.
- **Only the folder the owner agreed to is erased**, `<persona_roots>/<id>`, recognised by device and
  inode, checked when shown and again before erasing. Anything unusual about it, a nested Git
  checkout or unreadable mounts included, keeps it. It is emptied through open folder handles
  (`/proc/self/fd`), never across a mount, so nothing swapped in meanwhile is followed; without
  `/proc` no folder is erased. Where a file is expected only a regular file is removed.
- **The id is an identity.** It names the folder, the database, tasks, rights, workflows and
  Telegram topics. Renaming changes a displayed name only. The persona's model assignment goes with
  it, through the administration's audited write, so an id used again inherits nothing.
- **A pause uses the engine's existing persona state.** Work waits rather than being lost: events
  are held and released, one-shot missions are put off, recurring ones skip what they missed. A
  queued run is not claimed, and a claimed one goes back to the queue between two steps, at its
  position. A step being executed finishes. An agent turn the pause refused a call is asked again
  only when none of its calls may have acted; otherwise the run ends rather than act twice.

## Consequences

Data stays on disk between the confirmation and the restart, what the persona adds to its folder
meanwhile is erased too, and the page says both. Remembered facts are append-only in the register;
the erasure lifts that guard for the persona's rows alone, in one transaction. A home moved to
another path between the two halves does not match its own record: the deletion must be confirmed
again. A release older than this decision ignores the marker; the definition moved aside keeps it
from serving a persona of the owner's, but it writes a built-in one again.
