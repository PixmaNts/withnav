# The detail of finished runs is erased after a while

Status: accepted (owner, 2026-12-21: on by default, 30 days, adjustable in the page). Follows
[0018](0018-assistant-sqlite-storage.md) and section 5 of the
[storage specification](../architecture/assistant-tech/02-data-and-storage.md).

## Context

Nothing in `engine.db` was ever deleted. Event contents, step results and tool answers, often
private, stayed readable for as long as the home existed, although the product specification
promised 30 days. Several of the same rows are also what stops the engine from handling an event
twice or sending something twice, so deleting them by age would break those guarantees.

## Decision

- **Contents are blanked, rows stay.** A run is erased whole or not at all, with its mark
  (`run_erasure`), in one transaction.
- **Only what nothing needs.** The run is final and ended more than N days ago; no effect or agent
  tool call of it is in progress or of unknown outcome with an incident the owner has not closed;
  none of its cards is pending; no run that called it goes on; no open task was created by it,
  owns it or reports its failure. Everything is checked again in the transaction that erases.
- **Small steps.** 20 runs per transaction, chosen outside the writer, after the recovery of
  start-up, then once a day and whenever the setting is saved. A purge killed between two
  transactions continues at the next one; its count is kept in the same transactions.
- **Really gone.** `secure_delete` zeroes freed content and the write-ahead log is emptied after a
  purge. Freed pages are reused; the file is not shrunk. A plain `VACUUM` is excluded: it may
  renumber the row ids that lists are paged by.
- **Only on a date that can be right.** A machine with a dead battery can boot a year ahead, and
  every run would then look expired. The last date known to be right is kept in `retention_clock`
  and advanced at each pass and every ten minutes. A date ahead of it by more than the running time
  measured on the monotonic clock plus 3 days (a weekend off), or behind it by more than an hour,
  suspends the purge: nothing is dated, nothing is erased, and every transaction checks again. It
  resumes after 24 hours of running, added up across restarts, on a date that stayed consistent,
  or at once when the owner confirms the date the page shows, refused if the clock moved since.
  The migration derives the first such date from the most recent instant the database holds,
  before the engine writes anything. A run that ended while the date was wrong is dated again when
  the date is believed (`run_end_seen`), so one that finished "in 2020" is not taken for an old one.
- **The setting** is a row of `setting` with a revision of its own: the shared one guards the model
  catalogue, whose open screens would otherwise be told their document changed. A setting that
  cannot be read erases nothing.

| Table | Erased | Kept, and why |
| --- | --- | --- |
| `event` | `payload`, once every run it started is erased | source and id, `content_hash`: a repeated event is a duplicate, or a conflict when changed, never a new run; the ids of clock and cron occurrences, which say what was already admitted (0017, 0032); `evidence`, the reference the product keeps |
| `event_conflict` | both contents | both digests: the conflict stays on record |
| `node_result` | `result`, `masked_input` | the path, durations and token counts (a decision's are copied out first) |
| `effect` | `arguments`, `outcome` | key, state, `message_id`, sending account, incident: an effect is never sent a second time |
| `effect_checkpoint` | the row, when one is left | nothing: it only serves a send in progress |
| `run` | nothing | state, dates, version, cause, `finished_sequence` for notifications |
| `output` | nothing | a workflow's journal, kept as long as the workflow declares and not as long as its traces; a repeated call of one request returns the same answer (0034) |
| `workflow_call`, `nested_call` | nothing | request ids and argument digests: a call is admitted once (0034) |
| `agent_call` | nothing (tool names and outcomes only) | whether an agent step may have acted |
| `seen_key` | nothing | what a workflow already saw (0030) |
| `card`, `card_withdrawal` | nothing | approvals and answers, bound to what the owner was shown (0024, 0025, 0026) |
| `grant_right`, `definition_version`, tasks, settings | nothing | rights, versions, the owner's board |

A run stopped on an unknown outcome records no end. Its age counts from the first purge that found
it ended (`run_end_seen`), so it is kept longer rather than less.

## Consequences

- An older release refuses a database at schema 32. Going back means putting back the copy the
  upgrade made (`engine.db.pre-migration-31-to-32.db`), and losing what happened since.
- A home left off for more than 3 days, or upgraded after more than 3 idle days, keeps everything
  for one more day of running, or until the owner confirms the date.
- A wrong date that stays consistent for a day of running is believed: no other clock is asked.
- The number the owner confirms for a shorter duration is a snapshot; the rule keeps applying, and
  a run that reaches the age before the purge starts is erased with the others.
- An existing home follows the setting from its first start on this version.
- Reading an erased run says so (`detail_erased_at`), to the page and to the Coordinator.
- Previewing a workflow change passes over erased events; before, one missing payload among the
  latest events refused the whole preview.
- Copies are not reached: backups, and the copy an upgrade makes of the database before it.
- Not covered: declared outputs and card texts have no age limit yet, a workflow cannot ask for a
  shorter duration, and an event that started no run keeps its content.

## Accepted limit: small jumps

Each absence of up to three days is believed, because a machine switched off for a weekend and a
clock that jumped by a weekend look the same without an outside time source. A clock that ran ahead
at many successive starts could therefore bring an erasure forward by the sum of those jumps, and
with a duration shorter than three days a single one is enough. A budget on the cumulated drift
would suspend the purge of any machine that is often switched off, so it was not added (review of
2026-12-22). The failure this protection is for, one large jump at boot, is refused.
