# Returning to an earlier workflow version proposes its content as a new version

Date: 2026-12-16

Status: Accepted. Builds on [0024](0024-workflow-modification.md). Specification:
[03-definitions.md](../architecture/bosco-tech/03-definitions.md) §5 ("Rollback creates a new
version whose content is the old one's").
Implemented on `feat/workflow-rollback`.

## Context

After 0024 a workflow can be modified and every version stays in `definition_version`, but the
owner could neither list them nor go back to one without copying a definition by hand. A rollback
that wrote `workflow.active_version` directly would skip the validation a modification gets,
leave the active version's tool grants and subscriptions out of step with the restored content,
and bypass the owner's approval of the rights the restored version asks for. An old version is
not safe to reactivate as it was: the catalogue it was validated against (tools, models,
personas, event kinds, other workflows) has moved since.

## Decision

- **A rollback is a proposal.** `Engine::propose_workflow_rollback(id, version)` reads the stored
  canonical definition of `version` and proposes it through the modification path, in the same
  writer transaction as the check that it differs from the active version. The result is the
  next number based on the active version, a change card whose `base_definition` is the active
  version and whose `definition` is the old content, and a rights delta recomputed against the
  active version. Activation, `stale_base` withdrawal, subscription and grant replacement,
  preserved `disabled` state and runs pinned to earlier versions are those of 0024. There is no
  direct activation, and no version is deleted or rewritten.
- **Refusals store nothing.** An unknown workflow (`not_found`), an unknown version
  (`unknown_version`) and a version that is the active one or has the same canonical hash
  (`already_active`) are refused before any write. A stored definition the current catalogue no
  longer accepts is refused with the validator's diagnostics. These three codes are not
  validator codes, so a caller tells a refused request from an invalid definition.
- **Same content under another number is "already active".** A modification once proposed
  unchanged can store the active content under a new number; returning to it would only ask the
  owner to approve a no-op, so it is compared on the canonical hash.
- **The history is metadata.** `GET /api/v1/workflows/{id}/versions` (Read) lists version, hash,
  base version, active flag, sentence and the state of the proposing card, newest first, from
  `definition_version`, `definition_change` and `card`: no migration. It carries no definition,
  which stays behind the Owner-only `/definition` route; the cards, also Read, already show each
  proposed definition. `POST /api/v1/workflows/{id}/rollback` is Owner (cookie, CSRF header,
  origin) and answers with the pending card.
- **The Coordinator gets no new tool.** `workflows_read` shows the active definition only; the
  owner returns to a version from the Versions tab, and the Coordinator can propose a definition
  the owner hands it with `workflow_propose`.

## Consequences

- Restoring a version is as safe as editing: the owner sees the diff and the rights that change
  before anything moves, and a catalogue that dropped a tool or model blocks the return instead
  of activating a broken workflow.
- Every return adds a version, so the history grows monotonically and shows what the workflow
  was at any point; the active number is never one used before.
- A pending return is replaced by any newer proposal on the same workflow, like any card.
- Removing a right by returning to a version without a tool does not revoke the grant rows of
  later versions, as in 0024.

## Notes

2026-12-22. The owner can withdraw a right in Administration › Droits. A return to a version that needs a
withdrawn right names it on the card, and only that approval gives it back.

2026-12-30. The card is now a proposal ([0024](0024-workflow-modification.md)): the rollback route answers with
its id, the history reads its state from `proposal`, and proposals are read on Owner routes only.
