//! The owner finishing an ordinary task as an event: the `kanban` source and the
//! `kanban.owner_done@1` kind, and the admission of one transition inside the task write that
//! makes it, for the workflows whose approved version names that task at the revision it left.
//!
//! The owner's two ways of finishing a task (the finish request and an edit to `done`) call
//! [`wake_on_owner_done`] in their own transaction, after their update applied. With no
//! eligible workflow it writes nothing and the write is exactly what it was. With one or more,
//! one event and one run per eligible workflow are stored with the task's new revision, or the
//! whole write is rolled back: a task is never left done without the wakes it owed.
#![allow(clippy::disallowed_macros)]

use std::sync::Arc;

use assistant_api::input::Admission;
use assistant_core::kanban::TaskState;
use rusqlite::{Transaction, params};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::admission::{Boundary, Policy, SourceProof, admit_within};
use super::demo::{StoredDefinition, pinned_allowance_ms};
use super::{Store, StoreError};
use crate::admission::ParsedEvent;
use crate::owner_done::{KIND, KIND_VERSION, SOURCE};
use crate::ports::clock::Clock;

/// What an owner's task write needs to admit its transition: the admission boundary of the open
/// store and the engine's clock, read inside the write's transaction.
#[derive(Clone)]
pub(crate) struct OwnerDoneWake {
    boundary: Boundary,
    clock: Arc<dyn Clock>,
}

/// Starts a run of exactly the workflows found eligible in the write's own transaction.
struct OwnerDonePolicy {
    workflows: Vec<String>,
}

impl Policy for OwnerDonePolicy {
    fn recheck(&self, _: &Transaction<'_>, proof: &SourceProof, _: i64) -> rusqlite::Result<bool> {
        Ok(proof.source_id == SOURCE
            && proof.credential_id == SOURCE
            && proof.credential_version == 1)
    }

    fn accepts_new(
        &self,
        _: &Transaction<'_>,
        _: &str,
        _: &ParsedEvent,
        _: i64,
    ) -> rusqlite::Result<Vec<String>> {
        Ok(Vec::new())
    }

    fn allowance_ms(&self, tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<i64> {
        pinned_allowance_ms(tx, workflow)
    }

    fn routes(&self, workflow: &str) -> bool {
        self.workflows.iter().any(|w| w == workflow)
    }
}

/// Aborts the task write: nothing of it, the task's new revision included, is kept.
fn abort(reason: String) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(reason.into())
}

/// The workflows the owner's finishing of `task`, to do at `before`, wakes now: enabled at an
/// active version whose one subscription is `kanban.owner_done@1` naming that task at that
/// revision, with their persona not paused and the workflow not paused by the owner. A disabled
/// workflow, a paused persona or a paused workflow is not woken and gets no held run: the
/// transition it missed is not replayed later. A stored definition that is not JSON is never
/// read past `json_valid` (SQLite's CASE is lazy), so a legacy row cannot fail the owner's task
/// write.
fn eligible(
    tx: &Transaction<'_>,
    task: &str,
    before: i64,
    now: i64,
) -> rusqlite::Result<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT w.id FROM workflow w
           JOIN subscription s ON s.workflow_id=w.id AND s.kind=?1 AND s.kind_version=?2
           JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id AND v.version=w.active_version
           LEFT JOIN persona p ON p.id=w.persona_id
         WHERE w.state='enabled' AND (p.state IS NULL OR p.state<>'paused')
           AND CASE WHEN json_valid(v.definition) THEN
                 json_array_length(v.definition,'$.subscribe')=1
                 AND json_extract(v.definition,'$.subscribe[0].event')=?1 || '@' || ?2
                 AND json_extract(v.definition,'$.subscribe[0].task_id')=?3
                 AND json_type(v.definition,'$.subscribe[0].revision')='integer'
                 AND json_extract(v.definition,'$.subscribe[0].revision')=?4
               END
         ORDER BY w.id",
    )?;
    let candidates: Vec<String> = statement
        .query_map(params![KIND, KIND_VERSION, task, before], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    drop(statement);
    let mut eligible = Vec::with_capacity(candidates.len());
    for workflow in candidates {
        if super::webhook::pause::paused(tx, &workflow)? {
            continue;
        }
        if super::webhook::pause::cap_reached(tx, &workflow, now)? {
            super::webhook::pause::record_cap_hit(tx, &workflow, now)?;
            continue;
        }
        eligible.push(workflow);
    }
    Ok(eligible)
}

/// Admits the owner's move of ordinary task `task` from to do to done, from revision `before`
/// to `after`, in `tx`, the task write's own transaction, for every workflow it is owed to; any
/// other move (another kind, another state, another target) admits nothing. Returns whether a
/// workflow was woken. An admission that does not store exactly one new event aborts `tx`.
#[allow(clippy::too_many_arguments)]
pub(super) fn wake_on_owner_done(
    tx: &Transaction<'_>,
    wake: &OwnerDoneWake,
    task: &str,
    kind: &str,
    from: &str,
    target: TaskState,
    before: u64,
    after: u64,
) -> rusqlite::Result<bool> {
    if kind != "task" || from != "todo" || target != TaskState::Done {
        return Ok(false);
    }
    let before_stored =
        i64::try_from(before).map_err(|_| abort("a task revision is out of range".into()))?;
    let now = crate::run::clock_ms(wake.clock.as_ref())
        .map_err(|error| abort(format!("the clock is out of range: {error:?}")))?;
    let workflows = eligible(tx, task, before_stored, now)?;
    if workflows.is_empty() {
        return Ok(false);
    }
    let occurred = OffsetDateTime::from_unix_timestamp_nanos(i128::from(now) * 1_000_000)
        .ok()
        .and_then(|at| at.format(&Rfc3339).ok())
        .ok_or_else(|| abort("the clock is out of range".into()))?;
    let bytes = crate::owner_done::event(task, after, &occurred);
    let event = ParsedEvent::parse(&bytes)
        .map_err(|_| abort("an owner completion did not parse".into()))?;
    tx.execute(
        "INSERT INTO source(id,kind) VALUES (?1,'kanban') ON CONFLICT(id) DO NOTHING",
        [SOURCE],
    )?;
    let proof = SourceProof {
        source_id: SOURCE.into(),
        credential_id: SOURCE.into(),
        credential_version: 1,
        signed_at_seconds: None,
    };
    let policy = OwnerDonePolicy { workflows };
    match admit_within(tx, &wake.boundary, &proof, &[event], now, &policy)? {
        Ok(outcomes) if matches!(outcomes[..], [Admission::Admitted { .. }]) => Ok(true),
        Ok(outcomes) => Err(abort(format!(
            "an owner completion was not admitted: {outcomes:?}"
        ))),
        Err(error) => Err(abort(format!(
            "an owner completion could not be admitted: {error:?}"
        ))),
    }
}

impl Store {
    /// Installs the `kanban` source and the `kanban.owner_done@1` kind when they are not there.
    pub(crate) async fn install_owner_done(
        &self,
        kind: StoredDefinition,
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            tx.execute(
                "INSERT INTO source(id,kind) VALUES (?1,'kanban') ON CONFLICT(id) DO NOTHING",
                [SOURCE],
            )?;
            tx.execute(
                "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
                 VALUES ('event_kind',?1,?2,?3,?4) ON CONFLICT DO NOTHING",
                params![kind.id, KIND_VERSION, kind.hash, kind.text],
            )?;
            Ok(())
        })
        .await
    }

    /// What the owner's task writes admit their transition with, at `clock`'s time.
    pub(crate) fn owner_done_wake(&self, clock: Arc<dyn Clock>) -> OwnerDoneWake {
        OwnerDoneWake {
            boundary: self.admission_boundary(),
            clock,
        }
    }
}
