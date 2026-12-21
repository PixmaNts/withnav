//! The pending workflow modification a replay snapshot binds to: the card is still pending and
//! unexpired, its binding is the one the owner saw, its base is still the workflow's active
//! version, and its stored proposed version still validates against that base. Reuses the
//! proposal and approval checks without their writes; an expired card is refused, never expired.

use rusqlite::{OptionalExtension, Transaction};

use super::{ChangeRow, Host, TARGET, change_row, still_valid_with};
use crate::store::simulation::{ReplayCandidate, ReplaySnapshotOutcome};

/// The pending, unexpired workflow change card `card_id` names, or the refusal that applies.
fn pending_workflow_change(
    tx: &Transaction<'_>,
    card_id: &str,
    now_ms: i64,
) -> rusqlite::Result<Result<ChangeRow, ReplaySnapshotOutcome>> {
    let card: Option<(String, i64, Option<String>)> = tx
        .query_row(
            "SELECT state, expires_at, change_id FROM card WHERE id=?1",
            [card_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((state, expires_at, change_id)) = card else {
        return Ok(Err(ReplaySnapshotOutcome::MissingCard));
    };
    if change_id.is_none() {
        return Ok(Err(ReplaySnapshotOutcome::NotChangeCard));
    }
    if state != "pending" {
        return Ok(Err(ReplaySnapshotOutcome::NotPending { state }));
    }
    if expires_at <= now_ms {
        return Ok(Err(ReplaySnapshotOutcome::Expired));
    }
    let Some(change) = change_row(tx, card_id)? else {
        return Ok(Err(ReplaySnapshotOutcome::Invalidated));
    };
    if change.target_kind != TARGET {
        return Ok(Err(ReplaySnapshotOutcome::NotWorkflowChange));
    }
    Ok(Ok(change))
}

/// Whether workflow `id` is still active at exactly `base_version`: the base freshness check
/// approval makes.
fn base_is_current(tx: &Transaction<'_>, id: &str, base_version: i64) -> rusqlite::Result<bool> {
    let active: Option<Option<i64>> = tx
        .query_row(
            "SELECT active_version FROM workflow WHERE id=?1",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(matches!(active, Some(Some(current)) if current == base_version))
}

/// Validate the card and its proposed version in `tx`, returning the candidate the snapshot is
/// bound to or the refusal that applies.
pub(crate) fn candidate(
    tx: &Transaction<'_>,
    card_id: &str,
    binding: &str,
    host: &Host,
    now_ms: i64,
) -> rusqlite::Result<Result<ReplayCandidate, ReplaySnapshotOutcome>> {
    let change = match pending_workflow_change(tx, card_id, now_ms)? {
        Ok(change) => change,
        Err(refusal) => return Ok(Err(refusal)),
    };
    let Some(base_version) = change.base_version else {
        return Ok(Err(ReplaySnapshotOutcome::NotModification));
    };
    if change.binding != binding {
        return Ok(Err(ReplaySnapshotOutcome::Changed));
    }
    if !base_is_current(tx, &change.target_id, base_version)? {
        return Ok(Err(ReplaySnapshotOutcome::StaleBase));
    }
    let Some(checked) = still_valid_with(tx, &change, host, now_ms, false)? else {
        return Ok(Err(ReplaySnapshotOutcome::Invalidated));
    };
    let Some(base) = checked.base.as_ref() else {
        return Ok(Err(ReplaySnapshotOutcome::Invalidated));
    };
    Ok(Ok(ReplayCandidate {
        workflow_id: checked.target_id,
        base_version: base.version,
        base_hash: base.hash.clone(),
        proposed_version: change.proposed_version,
        proposed_hash: change.proposed_hash,
        definition: checked.value,
    }))
}

/// The proposal a test-case run binds to: a pending workflow change card, new or modified, that
/// still validates. There is no binding to check (the cases name the card, and the owner still
/// approves a binding); a modification must still sit on the workflow's active version.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProposalCandidate {
    pub(crate) workflow_id: String,
    pub(crate) proposed_version: i64,
    pub(crate) proposed_hash: String,
    pub(crate) definition: serde_json::Value,
}

pub(crate) fn proposal(
    tx: &Transaction<'_>,
    card_id: &str,
    host: &Host,
    now_ms: i64,
) -> rusqlite::Result<Result<ProposalCandidate, ReplaySnapshotOutcome>> {
    let change = match pending_workflow_change(tx, card_id, now_ms)? {
        Ok(change) => change,
        Err(refusal) => return Ok(Err(refusal)),
    };
    if let Some(base_version) = change.base_version
        && !base_is_current(tx, &change.target_id, base_version)?
    {
        return Ok(Err(ReplaySnapshotOutcome::StaleBase));
    }
    let Some(checked) = still_valid_with(tx, &change, host, now_ms, false)? else {
        return Ok(Err(ReplaySnapshotOutcome::Invalidated));
    };
    Ok(Ok(ProposalCandidate {
        workflow_id: checked.target_id,
        proposed_version: change.proposed_version,
        proposed_hash: change.proposed_hash,
        definition: checked.value,
    }))
}
