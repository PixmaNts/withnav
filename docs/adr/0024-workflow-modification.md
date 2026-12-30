# A workflow is modified by proposing a new version based on its active version

Date: 2026-12-16

Status: Accepted. Specification: [bosco-engine.md](../architecture/bosco-engine.md) §4.7;
[03-definitions.md](../architecture/bosco-tech/03-definitions.md) §5. Related:
[0020](0020-workflow-closes-its-own-task.md), [0023](0023-task-steps-composable.md).
Implemented on `feat/workflow-modify`.

## Context

Until this change `propose_workflow` refused any definition whose `id` already existed
(`modification_unsupported`). The storage schema already had `definition_change.base_version`, a
`change_request` base hash, rights deltas with removed rights, and a `stale_base` withdrawal, but
the store never filled them: `still_valid` rejected a non-null base, `answer` withdrew any card
whose workflow existed, and `activate` inserted a new workflow row. The workflow change card in
the web app consequently treated every card as a new workflow and refused any removed right.

## Decision

- **Same id means a new version.** `checked` accepts an existing workflow id and reads its
  active version as the base; a workflow row without a readable active version is refused
  (`modification_unsupported`). Validation runs on the whole new definition against the current
  catalogue, with the candidate excluded from the conflicting-snapshot list. The card's request
  binds the base content hash and the rights delta computed from the base definition (added and
  removed MCP rights); the change row records `base_version`.
- **Approval checks the base.** `answer` withdraws the card as `stale_base` when a new workflow
  has appeared since (no base) or when the active version is no longer the change's base.
  `still_valid` re-validates the stored version against the same base version and recomputes the
  exact request and binding. A refused or expired card changes nothing.
- **Activation replaces the active version.** An approved modification updates the workflow's
  `active_version`, `persona_id` and `mode`, resets `failure_streak` to zero, keeps `disabled`
  when the owner had disabled it, replaces its `subscription` rows, and adds the new version's
  tool grants. The old version row and its grants stay, so runs already pinned to the old version
  can finish; `pinned_at` therefore requires the workflow to be enabled and the run's pinned
  version to exist rather than to equal the active version. New events are admitted at the new
  active version. There is no draining queue or held-run mechanism yet: an event admitted before
  approval runs on the old version, an event after approval on the new one.
- **Cards show the difference.** `CardChange` gains an optional `base_definition` (the base
  version as indented JSON) joined from the base version row. The web card shows a line diff
  between base and proposal, names the replaced version, and allows removed rights only when the
  delta matches the base's tool calls minus the proposal's. The Coordinator's `workflows_read`
  one-record answer now includes the active `definition` (and `definition_version`) so a
  modification can be proposed with the full current content.

## Consequences

- A workflow can be modified by conversation without losing its identity: subscriptions, persona
  and mode move atomically with approval, both versions remain stored, and a concurrent change
  makes the old card stale instead of silently overwriting.
- A pending card from a previous base is replaced when a new proposal targets the same id; two
  proposals on one base cannot both apply.
- Runs pinned to the superseded version continue while the workflow is enabled. While the new
  version is active, old runs still use their own definition and tool grants; there is no
  automatic revocation of old grants or draining of held events in this tranche.
- `inputs` stay refused, and there is no direct edit endpoint. Restoring an earlier version
  is a proposal of its content as a new version, see [0026](0026-workflow-rollback.md).
- Removing a tool right from the active version does not revoke the old version's grant row,
  which old pinned runs may still use; new runs use only the new version's grants.

## Notes

2026-12-22:

- An old run also finishes when its workflow was retired meanwhile (state `disabled`). It stops only if the
  workflow is `invalid` or its version is gone.
- The owner can withdraw a tool right, or a persona's right to execute, in Administration › Droits. The
  withdrawal covers every version of the workflow.

2026-12-30. The card is now a proposal (table `proposal`), which the owner accepts or refuses on the page and
which does not expire. It names the version it offers and the one it is based on; `definition_change`, the
stored request and its binding are gone. The difference, the rights and the checks are made again each time it
is read and when it is accepted (`acceptable`, in `store/definitions/mod.rs`). A proposal whose base is no
longer the active version is not withdrawn: it says why it cannot be accepted (`stale_base`). `CardChange` is
now `DefinitionChange`.
