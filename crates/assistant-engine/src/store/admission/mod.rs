//! Transactional admission identity and fan-out; transport remains separate.
#![allow(clippy::disallowed_macros)]

use super::{
    Store, StoreError,
    disk::{DiskFloor, DiskProbe},
};
use crate::admission::ParsedEvent;
use crate::{ports::clock::Clock, run::clock_ms};
use assistant_api::input::Admission;
use rusqlite::{OptionalExtension, Transaction, params};
use std::sync::{Arc, Mutex};

/// Verified by the transport; the store must recheck it against current state.
pub(crate) struct SourceProof {
    pub(super) source_id: String,
    pub(super) credential_id: String,
    pub(super) credential_version: i64,
    pub(super) signed_at_seconds: Option<i64>,
}

impl SourceProof {
    /// The proof of a trigger the store raises itself, which holds no secret: the source is its
    /// own credential, at its first and only version.
    pub(crate) fn internal(source: &str) -> Self {
        Self {
            source_id: source.into(),
            credential_id: source.into(),
            credential_version: 1,
            signed_at_seconds: None,
        }
    }

    pub(crate) fn is_internal(&self, source: &str) -> bool {
        self.source_id == source && self.credential_id == source && self.credential_version == 1
    }

    fn is_fresh(&self, now_ms: i64) -> bool {
        self.signed_at_seconds.is_none_or(|seconds| {
            (i128::from(now_ms) - i128::from(seconds) * 1_000).abs() <= 300_000
        })
    }
}

/// What a trigger decides about its own admission. Implementations read through the admission's
/// transaction and may record there why they refused; a failed check is never a permission.
pub(crate) trait Policy: Send + Sync {
    fn recheck(
        &self,
        tx: &Transaction<'_>,
        proof: &SourceProof,
        now_ms: i64,
    ) -> rusqlite::Result<bool>;
    fn accepts_new(
        &self,
        tx: &Transaction<'_>,
        source: &str,
        event: &ParsedEvent,
        now_ms: i64,
    ) -> rusqlite::Result<Vec<String>>;
    /// The time a run of `workflow` may take: the one its active version pins.
    fn allowance_ms(&self, tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<i64> {
        pinned_allowance_ms(tx, workflow)
    }
    /// Whether an event of this admission starts a run of `workflow`, one of those subscribed
    /// to its kind: every one of them unless the source addresses one workflow by name.
    fn routes(&self, _workflow: &str) -> bool {
        true
    }
    /// Whether `workflow` alone gets no run of this event, which is still stored for the others:
    /// no by default, for the sources that check their one workflow before admitting.
    fn withholds(&self, _: &Transaction<'_>, _workflow: &str, _now: i64) -> rusqlite::Result<bool> {
        Ok(false)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Outcome {
    Unauthorized,
    InvalidNew(Vec<String>),
    NewIdentity,
    Admitted(i64),
    Duplicate(i64),
    Conflict(i64),
}

/// Only committed outcomes may be returned to the caller. The identity-only
/// intermediate never has an acknowledgement representation.
fn api_outcome(outcome: &Outcome) -> Option<Admission<String>> {
    match outcome {
        Outcome::Unauthorized => Some(Admission::Unauthorized),
        Outcome::InvalidNew(errors) => Some(Admission::Invalid {
            errors: errors.clone(),
        }),
        Outcome::NewIdentity => None,
        Outcome::Admitted(id) => Some(Admission::Admitted { admission_id: *id }),
        Outcome::Duplicate(id) => Some(Admission::Duplicate { admission_id: *id }),
        Outcome::Conflict(_) => Some(Admission::Conflict),
    }
}

/// The allowance, in milliseconds, of `workflow`'s active version.
pub(super) fn pinned_allowance_ms(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<i64> {
    {
        tx.query_row(
            "SELECT json_extract(v.definition,'$.limits.allowance_s') * 1000 FROM workflow w
             JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id AND v.version=w.active_version
             WHERE w.id=?1",
            [workflow],
            |r| r.get(0),
        )
    }
}

/// The next admission sequence, shared by event admission and targeted call admission so both
/// orders are one monotone sequence across events and runs.
pub(super) fn next_admission_sequence(tx: &Transaction<'_>) -> rusqlite::Result<i64> {
    let previous: i64 = tx.query_row("SELECT max(COALESCE((SELECT seq FROM sqlite_sequence WHERE name='event'),0), COALESCE((SELECT max(admission_sequence) FROM event),0), COALESCE((SELECT max(admission_sequence) FROM run),0))", [], |r| r.get(0))?;
    previous
        .checked_add(1)
        .ok_or(rusqlite::Error::IntegralValueOutOfRange(0, previous))
}

/// Stores `event` and one run per workflow it routes to. A paused persona holds its workflow's
/// run unless `persona_pause_holds` is false: a paused webhook workflow keeps its new event as a
/// run pinned to the active version, which its claim barrier keeps from starting.
pub(super) fn persist_new(
    tx: &Transaction<'_>,
    proof: &SourceProof,
    event: &ParsedEvent,
    now: i64,
    policy: &dyn Policy,
    persona_pause_holds: bool,
) -> rusqlite::Result<i64> {
    let (kind, version) = event.kind();
    let payload = serde_json::to_string(&event.envelope().payload)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    let evidence = event.envelope().evidence.as_ref().and_then(|e| e.as_ref());
    let sequence = next_admission_sequence(tx)?;
    tx.execute("INSERT INTO event (admission_id,source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash,payload,evidence) VALUES (?1,?2,?3,?4,?5,'external',?6,?7,?1,?8,?9,?10)", params![sequence,proof.source_id,event.envelope().id,kind,version,event.envelope().occurred,now,event.digest(),payload,evidence])?;
    let id = sequence;
    let mut query = tx.prepare("SELECT w.id,w.state,w.active_version,p.state FROM subscription s JOIN workflow w ON w.id=s.workflow_id LEFT JOIN persona p ON p.id=w.persona_id WHERE s.kind=?1 AND s.kind_version=?2 ORDER BY w.id")?;
    let mut rows = query.query(params![kind, version])?;
    while let Some(row) = rows.next()? {
        let workflow: String = row.get(0)?;
        if !policy.routes(&workflow) {
            continue;
        }
        let state: String = row.get(1)?;
        // Retired by its owner: no run, and nothing kept to be replayed for it.
        if state == "disabled" {
            continue;
        }
        if policy.withholds(tx, &workflow, now)? {
            continue;
        }
        let version: Option<i64> = row.get(2)?;
        let persona: Option<String> = row.get(3)?;
        let held = state != "enabled"
            || (persona_pause_holds && persona.as_deref() == Some("paused"))
            || version.is_none();
        let allowance = if held {
            None
        } else {
            Some(policy.allowance_ms(tx, &workflow)?)
        };
        let run_id = crate::ids::event_run(id, &workflow);
        tx.execute("INSERT INTO run(id,event_admission_id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms) VALUES (?1,?2,?3,?4,?5,?6,?7)", params![run_id,id,workflow,if held {None} else {version},if held {"held"} else {"queued"},sequence,allowance])?;
    }
    Ok(id)
}

fn apply_batch(
    tx: &Transaction<'_>,
    proof: &SourceProof,
    events: &[ParsedEvent],
    now: i64,
    policy: &dyn Policy,
) -> rusqlite::Result<Vec<Outcome>> {
    events
        .iter()
        .map(|event| {
            let result = resolve_identity(tx, proof, event, now, policy)?;
            if result == Outcome::NewIdentity {
                persist_new(tx, proof, event, now, policy, true).map(Outcome::Admitted)
            } else {
                Ok(result)
            }
        })
        .collect()
}

fn release_held(
    tx: &Transaction<'_>,
    workflow_id: &str,
    allowance_ms: i64,
) -> rusqlite::Result<usize> {
    if allowance_ms < 0 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    tx.execute("UPDATE run SET state='queued', definition_version=(SELECT active_version FROM workflow WHERE id=run.workflow_id), remaining_allowance_ms=?1 WHERE workflow_id=?2 AND state='held' AND EXISTS (SELECT 1 FROM workflow w LEFT JOIN persona p ON p.id=w.persona_id WHERE w.id=run.workflow_id AND w.state='enabled' AND w.active_version IS NOT NULL AND (w.persona_id IS NULL OR p.state='enabled')) AND EXISTS (SELECT 1 FROM event e JOIN subscription s ON s.kind=e.kind AND s.kind_version=e.kind_version AND s.workflow_id=run.workflow_id WHERE e.admission_id=run.event_admission_id)", params![allowance_ms,workflow_id])
}

pub(super) fn resolve_identity(
    tx: &Transaction<'_>,
    proof: &SourceProof,
    event: &ParsedEvent,
    now: i64,
    policy: &dyn Policy,
) -> rusqlite::Result<Outcome> {
    if !proof.is_fresh(now) || !policy.recheck(tx, proof, now)? {
        return Ok(Outcome::Unauthorized);
    }
    let existing: Option<(i64, String)> = tx
        .query_row(
            "SELECT admission_id,content_hash FROM event WHERE source_id=?1 AND event_id=?2",
            params![proof.source_id, event.envelope().id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((id, hash)) = existing {
        if hash == event.digest() {
            return Ok(Outcome::Duplicate(id));
        }
        tx.execute(
            "INSERT INTO event_conflict (admission_id,original_hash,conflicting_hash,received)
             VALUES (?1,?2,?3,?4)",
            params![id, hash, event.digest(), now],
        )?;
        return Ok(Outcome::Conflict(id));
    }
    let errors = policy.accepts_new(tx, &proof.source_id, event, now)?;
    if !errors.is_empty() {
        return Ok(Outcome::InvalidNew(errors));
    }
    // The caller must insert the event and its runs in this same transaction.
    Ok(Outcome::NewIdentity)
}

/// The checks of the admission boundary that need the open store: the database file is still
/// the one opened, and the disk keeps its floor.
#[derive(Clone)]
pub(super) struct Boundary {
    #[cfg(unix)]
    identity: Result<super::disk::real::DatabaseIdentity, String>,
    #[cfg(not(unix))]
    path: Arc<std::path::PathBuf>,
    probe: Arc<dyn DiskProbe>,
}

/// Admits `events` at `now` in `tx`, a transaction its caller owns and commits: the boundary's
/// identity and disk checks, then identity resolution and fan-out, each event with its runs.
/// `Ok(Err(_))` writes nothing of the events; the caller decides whether its own writes still
/// commit.
pub(super) fn admit_within(
    tx: &Transaction<'_>,
    boundary: &Boundary,
    proof: &SourceProof,
    events: &[ParsedEvent],
    now: i64,
    policy: &dyn Policy,
) -> rusqlite::Result<Result<Vec<Admission<String>>, BatchError>> {
    if let Err(error) = check_boundary(tx, boundary) {
        return Ok(Err(error));
    }
    apply_batch(tx, proof, events, now, policy)
        .and_then(|outcomes| {
            outcomes
                .iter()
                .map(|outcome| api_outcome(outcome).ok_or(rusqlite::Error::InvalidQuery))
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map(Ok)
}

/// The boundary's identity and disk checks, made before any identity is resolved: low space
/// blocks the whole admission boundary, retries and duplicates included.
pub(super) fn check_boundary(tx: &Transaction<'_>, boundary: &Boundary) -> Result<(), BatchError> {
    // Only the Unix identity check reads the database through the transaction.
    #[cfg(not(unix))]
    let _ = tx;
    #[cfg(unix)]
    let identity_check = || {
        boundary
            .identity
            .as_ref()
            .map_err(|error| {
                std::io::Error::other(format!("open database identity unavailable: {error}"))
            })?
            .check(tx)
    };
    #[cfg(unix)]
    if let Err(error) = identity_check() {
        return Err(BatchError::DiskFloor(DiskFloor::Unavailable(error)));
    }
    #[cfg(unix)]
    let measured_path = boundary
        .identity
        .as_ref()
        .expect("checked identity")
        .original_path();
    #[cfg(not(unix))]
    let measured_path = boundary.path.as_path();
    let floor = DiskFloor::check(boundary.probe.as_ref(), measured_path);
    #[cfg(unix)]
    if let Err(error) = identity_check() {
        return Err(BatchError::DiskFloor(DiskFloor::Unavailable(error)));
    }
    if !floor.is_sufficient() {
        return Err(BatchError::DiskFloor(floor));
    }
    Ok(())
}

impl Store {
    pub(super) async fn admit_batch<F>(
        &self,
        proof: SourceProof,
        events: Vec<ParsedEvent>,
        clock: Arc<dyn Clock>,
        policy: Arc<dyn Policy>,
        acknowledge: F,
    ) -> Result<(), BatchError>
    where
        F: FnOnce(&[Admission<String>]) + Send + 'static,
    {
        let probe: Arc<dyn DiskProbe> = Arc::new(super::disk::real::FilesystemProbe);
        self.admit_batch_with_probe(proof, events, clock, policy, probe, acknowledge)
            .await
    }

    /// [`Store::admit_batch`] for a trigger that raises one event: what became of it.
    pub(crate) async fn admit_one(
        &self,
        proof: SourceProof,
        event: ParsedEvent,
        clock: Arc<dyn Clock>,
        policy: Arc<dyn Policy>,
    ) -> Result<Admission<String>, StoreError> {
        let outcome = Arc::new(Mutex::new(None));
        let captured = outcome.clone();
        self.admit_batch(proof, vec![event], clock, policy, move |outcomes| {
            *captured.lock().expect("not poisoned") = outcomes.first().cloned();
        })
        .await
        .map_err(|error| match error {
            BatchError::Store(error) => error,
            BatchError::Clock(_) => StoreError::Input("the clock is out of range"),
            BatchError::DiskFloor(_) => StoreError::Input("too little disk space to admit"),
        })?;
        let outcome = outcome.lock().expect("not poisoned").take();
        outcome.ok_or(StoreError::Input("admission returned no outcome"))
    }

    async fn admit_batch_with_probe<F>(
        &self,
        proof: SourceProof,
        events: Vec<ParsedEvent>,
        clock: Arc<dyn Clock>,
        policy: Arc<dyn Policy>,
        probe: Arc<dyn DiskProbe>,
        acknowledge: F,
    ) -> Result<(), BatchError>
    where
        F: FnOnce(&[Admission<String>]) + Send + 'static,
    {
        let boundary = self.admission_boundary_with_probe(probe);
        self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) {
                Ok(now) => now,
                Err(error) => return Ok(Err(BatchError::Clock(error))),
            };
            admit_within(tx, &boundary, &proof, &events, now, policy.as_ref())
        })
        .await
        .map_err(BatchError::Store)?
        .map(|outcomes| acknowledge(&outcomes))
    }

    /// What an admission made inside a transaction another write owns checks, as
    /// [`Store::admit_batch`] does: the open database's identity and the disk floor.
    pub(super) fn admission_boundary(&self) -> Boundary {
        self.admission_boundary_with_probe(Arc::new(super::disk::real::FilesystemProbe))
    }

    pub(super) fn admission_boundary_with_probe(&self, probe: Arc<dyn DiskProbe>) -> Boundary {
        Boundary {
            #[cfg(unix)]
            identity: self.disk_identity.clone(),
            #[cfg(not(unix))]
            path: self.path.clone(),
            probe,
        }
    }

    #[cfg(test)]
    async fn admit_identity(
        &self,
        proof: SourceProof,
        event: ParsedEvent,
        clock: Arc<dyn Clock>,
        policy: Arc<dyn Policy>,
    ) -> Result<Outcome, StoreError> {
        self.write(move |tx| {
            let now = clock_ms(clock.as_ref()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            resolve_identity(tx, &proof, &event, now, policy.as_ref())
        })
        .await
    }
}

#[derive(Debug)]
pub(super) enum BatchError {
    Store(StoreError),
    Clock(crate::run::RunError),
    DiskFloor(DiskFloor),
}

#[cfg(test)]
mod tests;
