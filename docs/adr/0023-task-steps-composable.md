# Task steps compose with every trigger, quote the revision they read, and assign a served persona

Date: 2026-12-15

Status: Accepted. Specification: [assistant-engine.md](../architecture/assistant-engine.md) §4 and
§6.1; [03-definitions.md](../architecture/assistant-tech/03-definitions.md) §2; related:
[0020](0020-workflow-closes-its-own-task.md) (the narrow close rule). Implemented on
`feat/compose-tasks`.

## Context

A workflow containing any `task` step was accepted only when it subscribed to exactly one
server-built event kind, because the engine treated "may create a task" and "may read an event
payload" as one capability (`engine_checks`). Cron, one-shot clock, webhook and owner-done
triggers carry no payload, so none of them could create, find or update a task — not even a task
with a literal title or a lookup by category.

Three smaller gaps sat beside it:

- `find` returned only `task_id`, so a later `update` had no revision to quote and overwrote a
  task that had changed in between.
- `update`'s `revision` was optional, with the same lost-update risk.
- `task.create.assignee` was fixed to `owner`, so a workflow could not prepare a task for a
  persona it already serves.

The workflow engine already refuses any expression that reads `event` when the workflow has no
typed payload schema (`event_schema_unavailable`). The blanket task refusal duplicated that rule
too broadly.

## Decision

- **Separate creating a task from reading an absent payload.** The blanket
  `unsupported_task_source` refusal is removed. A `task` step is valid on any trigger; an
  expression reading `event` on a payload-less trigger is still refused by the validator. A
  task title or data is marked as outside text (`task_external_text`, provenance `external`) only
  when one of its expressions reads `event`; literals, `now` and earlier engine results stay
  ordinary workflow provenance.
- **The revision circulates.** `find` returns `task_id` and `revision` (the stored revision it
  read); `create` returns `task_id` and `revision` 0. Both are typed for later expressions by
  `blocks::result_type`. `update` requires `revision` in the definition schema, so a new workflow
  quotes the revision it read (typically `found.revision` or `created.revision`); a task that
  moved since is refused as `task_revision_changed` without writing anything. The runtime keeps
  tolerating an absent revision so already-active stored versions keep running unchanged; only
  newly proposed versions must carry it.
- **Controlled literal assignment.** `task.create.assignee` is a literal, not an N0 expression:
  `owner`, or `persona:<id>` where `<id>` is a persona the host serves. The engine checks it at
  proposal and again at approval (`unknown_assignee` otherwise). The task stays in `todo`, the
  creator remains `Creator::Workflow { linked_persona }` (the workflow's own persona), and
  assignment grants no transition rights: the close rule of ADR 0020 and the board's transition
  matrix are unchanged. `may_create` accepts a non-empty persona assignee for a workflow; the
  host's roster check is what restricts it to served personas.
- **Documentation and skill** state the payload-less behavior, the exposed revision and the
  required update revision, and the assignee choices; existing examples and tests now carry
  `revision`.

## Consequences

- A cron, clock, webhook or owner-done workflow can create a task with a literal title/data (or
  values computed by a transform, tool, decision or agent step) and assign it to a served persona;
  a lookup or update by literal criteria works on those triggers as well.
- An update that forgets the revision is refused at proposal, and a stale revision is refused at
  runtime with the task unchanged. A second update of the same task needs the new revision, e.g.
  a fresh `find`.
- Assignment does not start a persona; no dispatcher or execution right was added. The stored
  creator still names only the workflow's linked persona, so two workflows of the same persona
  remain indistinguishable for the close rule until a schema change records the workflow id.
- An outside-text task created from an event keeps its provenance; a task built from literals is
  no longer marked as quoting an event.

## Notes

2026-12-22. « Assignment does not start a persona » was true when written. A task may now start by itself, when the
persona's switch is on and the workflow asked for it ([0029](0029-automatic-tasks.md)).
