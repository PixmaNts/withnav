//! The workflow proposal a simulation runs: still open, its base still active and its version
//! still valid against it. The checks acceptance makes, without asking the host what it can run.

use rusqlite::Transaction;

use super::{Host, TARGET, acceptable, offered};
use crate::store::simulation::{ReplayCandidate, ReplaySnapshotOutcome};

pub(crate) fn candidate(
    tx: &Transaction<'_>,
    proposal: &str,
    host: &Host,
    now_ms: i64,
) -> rusqlite::Result<Result<ReplayCandidate, ReplaySnapshotOutcome>> {
    let Some(offered) = offered(tx, proposal)?.filter(|offered| offered.open) else {
        return Ok(Err(ReplaySnapshotOutcome::Missing));
    };
    if offered.kind != TARGET {
        return Ok(Err(ReplaySnapshotOutcome::NotWorkflow));
    }
    let checked = match acceptable(tx, &offered, host, now_ms, false)? {
        Ok(checked) => checked,
        Err(why) => return Ok(Err(ReplaySnapshotOutcome::Blocked(why))),
    };
    Ok(Ok(ReplayCandidate {
        workflow_id: checked.target_id,
        base_version: offered.offer.base,
        proposed_version: offered.offer.version,
        proposed_hash: hex::encode(checked.canonical.sha256),
        definition: checked.value,
    }))
}
