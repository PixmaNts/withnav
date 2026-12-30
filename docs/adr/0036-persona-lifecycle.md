---
title: "A deleted persona disappears and is erased at once"
date: 2026-12-22
status: accepted
scope: "WithNav Assistant: pausing, naming and deleting personas"
---

# A deleted persona disappears and is erased at once

The owner decided that deleting a persona erases its conversations and files after an
explicit confirmation, and that nothing he changes waits for a restart (2026-12-24).

## Decision

- **The engine record decides.** The confirmation takes the persona out of the definitions in
  effect, then, in one transaction, gives its open tasks to the owner, revokes its rights and records
  the deletion. Its service is closed and its data erased, and the record is dropped. The next start
  finishes a recorded deletion before it serves any persona; every erasing step can be repeated, and a
  failure is kept, shown and tried again. The marker `<personas_dir>/<id>.deleted` only keeps the
  persona from being served, and a built-in one from being written again.
- **Only the folder the owner agreed to is erased**, `<persona_roots>/<id>`. It stays, and the page
  says so before the confirmation, when the owner chose the place (`bosco.json`), when a persona was
  told to work in it or around it, when it holds a Git checkout, or when another disk is mounted in
  or on it (a bind mount of the same disk is not seen). A link in it is removed, never followed.
- **The id is an identity.** It names the folder, the database, tasks, rights, workflows and
  Telegram topics. Renaming changes a displayed name only. The persona's model assignment goes with
  it, through the administration's own write, so an id used again inherits nothing.
- **A pause uses the engine's existing persona state.** Work waits rather than being lost: events
  are held and released, one-shot scheduled tasks are put off, recurring ones skip what they missed. A
  queued run is not claimed, and a claimed one goes back to the queue between two steps, at its
  position. A step being executed finishes. An agent turn the pause refused a call is asked again
  only when none of its calls may have acted; otherwise the run ends rather than act twice.
