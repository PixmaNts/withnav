# The host writes a backup of the home every night

Status: accepted (owner, 2026-12-22: on by default, 03:00, 7 kept, adjustable in the page). Amends
the backup and restore sentences of [0018](0018-assistant-sqlite-storage.md).

## Context

[0018](0018-assistant-sqlite-storage.md) promised a nightly copy of `engine.db`. Until now a backup
existed only when the owner clicked or typed a command. Conversations, memory and configuration live
outside `engine.db`, so a copy of that file alone does not bring an assistant back.

## Decision

- The host writes, once per date of the owner's calendar ([0038](0038-time-zones.md)), the same
  backup of the whole home as the page: same code, folder, format, free-space check and permit, off
  the asynchronous threads. It waits for one being written by hand.
- **Which date.** An attempt is due from the chosen hour of the first local date that has no
  automatic backup, today included. The dates served are kept as a set (the last 64). A "latest date
  served" would silence every night until a date reached by a wrong clock; the set does not, and a
  date never gets two. The hour is resolved as schedules are: a missing one when the clocks change,
  a repeated one at its first instant. A date passed without the host being on is not made up for:
  the backup of the day it comes back holds the same data.
- **Failure.** Tried again an hour later, a failure dated in the future delaying nothing. The attempt
  is recorded before it starts, so a host killed by its own backup does not begin again at each
  restart. The manifest is written last: a folder without one is a cut-off attempt, removed by
  the next attempt before it measures the space.
- **Rotation.** Only a real folder (not a link) with both the exact name and the manifest mark of an
  automatic backup is counted or deleted, after the new one's manifest is read back and every file
  it names found at its size. The mark holds a rank in the series, which orders the deletions: a wrong clock cannot
  make the newest look oldest. The settings are read again at that moment; turned off meanwhile,
  nothing is deleted.
- **State** (`data/automatic-backups.json`): no migration, readable by health without the host, and
  left out of backups, since it describes a folder a restored home does not have.
- **Settings** (`backups` in `config/assistant.json`): that file refuses unknown keys at start, so
  the key exists only while a value differs from its default. An owner who changed nothing can go
  back to an older release.
- **Telling.** One line through the channel's existing problem notices, keyed by the last success,
  for two failures in a row or three days without a success. The silence must have been seen for an
  hour: a host that was off for a week is about to catch up.

## Consequences

- The backups are on the same disk as the home. They protect against a mistake or a bad update, not
  against losing the disk; the page says so and names the folder to copy.
- Each backup is a whole copy: seven of them take seven times the home, and the page shows how much.
- A stop while a backup is being copied waits for the copy, as for one made from the page, and may be
  cut off by systemd; that attempt is then a failure, made again an hour after it began.
- **A restored home continues its unfinished runs**, contrary to what 0018 planned. Proven by
  `crates/assistant/tests/host_restore_runs.rs`: a run queued in the backup and finished since by the
  source home runs again and sends its external call a second time; one waiting for the owner does so
  only if he answers again; one caught in the middle of a call never repeats it and leaves an
  incident. `restore` prints their number. Holding them until the owner decides is not done here.
