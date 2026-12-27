# The host writes a backup of the home every night

Status: accepted (owner, 2026-12-22: on by default, 03:00, 7 kept, adjustable in the page). Amends
the backup and restore sentences of [0018](0018-assistant-sqlite-storage.md).

## Context

[0018](0018-assistant-sqlite-storage.md) promised a nightly copy of `engine.db`. Until now a backup
existed only when the owner clicked or typed a command. Conversations, memory and configuration live
outside `engine.db`, so a copy of that file alone does not bring an assistant back.

## Decision

- The host writes, every night at the hour the owner chose ([0038](0038-time-zones.md)), the same
  backup of the whole home as the page: same code, folder, format and permit, off the asynchronous
  threads. It waits for one being written by hand.
- **When.** One is due when none succeeded since that hour last passed: a host off at that hour
  makes it at its next start, once. Several nights missed make one backup: it holds the same data.
- **Failure.** Tried again an hour later. The manifest is written last: a folder without one is a
  cut-off attempt, removed by the next one.
- **Rotation.** After a success, the automatic backups (their name says so) beyond the number kept
  are deleted, the most recent ones staying and never the one just made. The settings are read again
  at that moment; turned off meanwhile, nothing is deleted.
- **State** (`data/automatic-backups.json`): the last success and the last failure, readable by
  health without the host, and left out of backups, since it describes a folder a restored home does
  not have.
- **Settings** (`backups` in `config/bosco.json`): that file refuses unknown keys at start, so
  the key exists only while a value differs from its default. An owner who changed nothing can go
  back to an older release.

## After a restore

The source home may have gone on after the backup, so its copy must not do anything it may have
done. A test showed that a queued run finished since by the source home was run again by the copy
and sent its external call a second time (2026-12-22).

- **The mark.** `restore` writes `data/restored.mark`, holding the restore's id, the backup's date and
  counters of its `engine.db`, before any other file. The first `serve` settles the home before it starts anything and only then removes it. A file
  rather than a row: a backup may hold a database of an older schema, or none, and an older release
  ignores it. Backups leave it out.
- **One transaction** (`store/restored.rs`) stops every unfinished run through the code that ends a
  cancelled one, skips the schedules, HTTP sources and missions due since, blocks the tasks an
  automatic persona would take, and writes the summary incident. The incident's id is the
  restore's: a start cut off between the commit and the removal finds it and changes nothing.
- **Schedules** are skipped with the cursors a workflow brought back from retirement already uses,
  whatever `catch_up` says.
- **Automatic tasks** are blocked, not failed: putting one back to do is the owner's agreement. Only
  those of a persona whose switch is on are, the others start by hand anyway.
- **Telegram** forgets its position in the message queue, which is what a first start does.
- **Browsers** *(added 2026-12-22 with [0043](0043-behind-a-trusted-proxy.md))*: `restore` removes
  every browser session and pending link from the copy, and the first `serve` does it again while the
  mark is there: a restore killed in between leaves the database as it was copied. The backup still
  held those of the browsers disconnected since, which were then accepted again. A file they cannot be
  removed from refuses the start. The rest of `browser.db`, the password account included, is kept.
- A failure to settle refuses the start: serving would do what the mark is there to prevent. The
  error names the mark and what removing it means.
- **A clock earlier than the backup** refuses the start too. The skips count up to the present: with
  a clock a day behind, a probe saw three missed occurrences run once the clock was right.
- **A home already in use** is left alone. An older release ignores the mark; settling weeks later
  would stop runs the owner relies on. The counters move with every event, run, task, card, mission
  and schedule, and not with what an offline command or a start writes before its workers. When they
  moved, the mark is removed and one incident says that nothing was stopped. Their formula is part of
  the mark's format: another release must compute the same.

## Consequences

- The backups are on the same disk as the home. They protect against a mistake or a bad update, not
  against losing the disk; the page says so and names the folder to copy.
- Each backup is a whole copy: seven of them take seven times the home, and the page shows how much.
- A stop while a backup is being copied waits for the copy, as for one made from the page, and may be
  cut off by systemd; the next start makes it again.
- A restored home knows nothing of what arrived after its backup. A workflow or an HTTP source that
  reads a mailbox or a feed again treats it as new at its next occurrence, even if the source home
  handled it. No local rule can tell; the incident and the README say so.
- An older release does not read the mark: a home restored by this release and first served by an
  older one goes on with its unfinished runs, as before. The next start on this release says so.
