//! The owner's notes in the store: one note starts one run of the one workflow it names. The
//! workflow must be enabled, at an active version, subscribed to the kind, its persona not
//! paused, and the workflow itself not paused: a paused workflow refuses with `workflow_paused`.
#![allow(clippy::disallowed_macros)]

use rusqlite::{OptionalExtension, Transaction, params};

use super::admission::{self, Event};
use super::{Store, StoreError};
use crate::notes::{KIND, KIND_VERSION};
use crate::refusal::{NoteReason, Refusal};

/// What admitting a note did.
#[derive(Debug, PartialEq)]
pub(crate) enum NoteAdmission {
    Admitted(i64),
    /// The same note was admitted before, as this one.
    Duplicate(i64),
    /// Its reference was used for another note.
    Conflict,
    /// The workflow takes no note: nothing is written.
    Refused(Refusal),
}

/// The version of `workflow` that takes a note now, or why none does.
fn taker(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<Result<i64, Refusal>> {
    if super::pause::paused(tx, workflow)? {
        return Ok(Err(Refusal::WorkflowPaused));
    }
    let row: Option<(String, Option<i64>, Option<String>, bool)> = tx
        .query_row(
            "SELECT w.state, w.active_version, p.state,
                    EXISTS(SELECT 1 FROM subscription s WHERE s.workflow_id=w.id AND s.kind=?2 AND s.kind_version=?3)
             FROM workflow w LEFT JOIN persona p ON p.id=w.persona_id WHERE w.id=?1",
            params![workflow, KIND, KIND_VERSION],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let why = match row {
        None => NoteReason::NotApproved,
        Some((_, None, _, _)) => NoteReason::NoActiveVersion,
        Some((state, _, _, _)) if state == "disabled" => NoteReason::Retired,
        Some((state, _, _, _)) if state != "enabled" => NoteReason::NotEnabled { state },
        Some((_, _, Some(persona), _)) if persona == "paused" => NoteReason::PersonaPaused,
        Some((_, _, _, false)) => NoteReason::NotSubscribed,
        Some((_, Some(version), _, true)) => return Ok(Ok(version)),
    };
    Ok(Err(Refusal::NoteNotTaken {
        workflow: workflow.to_owned(),
        why,
    }))
}

impl Store {
    /// Admits `event`, a note for `workflow` alone, at `now`.
    pub(crate) async fn admit_owner_note(
        &self,
        event: Event,
        workflow: String,
        now: i64,
    ) -> Result<NoteAdmission, StoreError> {
        self.write(move |tx| {
            let version = match taker(tx, &workflow)? {
                Ok(version) => version,
                Err(refusal) => return Ok(NoteAdmission::Refused(refusal)),
            };
            match admission::already_stored(tx, &event)? {
                Some((id, true)) => return Ok(NoteAdmission::Duplicate(id)),
                Some((_, false)) => return Ok(NoteAdmission::Conflict),
                None => {}
            }
            if super::limits::stopped_by_cap(tx, &workflow, now)? {
                return Ok(NoteAdmission::Refused(Refusal::RunsPerDayReached));
            }
            admission::store_for(tx, &event, now, &[(workflow, version)])
                .map(NoteAdmission::Admitted)
        })
        .await
    }
}
