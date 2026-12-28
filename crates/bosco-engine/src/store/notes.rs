//! The owner's notes as events: the owner source and the `owner.note@1` kind, installed in every
//! home, and the admission of one note for one named workflow through the real admission
//! transaction. The workflow must be enabled, at an active version, subscribed to the kind, its
//! persona not paused, and the workflow itself not paused: a paused workflow refuses with
//! `workflow_paused`. The run is that workflow's alone, never another subscriber's.
#![allow(clippy::disallowed_macros)]

use std::sync::{Arc, OnceLock};

use bosco_core::api::input::Admission;
use rusqlite::{OptionalExtension, Transaction, params};

use super::admission::{Policy, SourceProof};
use super::definitions::StoredDefinition;
use super::{Store, StoreError};
use crate::admission::ParsedEvent;
use crate::notes::{KIND, KIND_VERSION, SOURCE};
use crate::ports::clock::Clock;
use crate::refusal::{NoteReason, Refusal};

/// What admitting a note did.
#[derive(Debug, PartialEq)]
pub(crate) enum NoteAdmission {
    /// The admission's own answer.
    Answered(Admission<String>),
    /// The workflow takes no note: nothing is written.
    Refused(Refusal),
}

/// Admits the owner's note for `workflow` alone.
struct NotePolicy {
    workflow: String,
    /// Why the note was refused: the admission itself carries words alone.
    refused: Arc<OnceLock<Refusal>>,
}

impl Policy for NotePolicy {
    fn recheck(&self, _: &Transaction<'_>, proof: &SourceProof, _: i64) -> rusqlite::Result<bool> {
        Ok(proof.is_internal(SOURCE))
    }

    fn accepts_new(
        &self,
        tx: &Transaction<'_>,
        _: &str,
        _: &ParsedEvent,
        now_ms: i64,
    ) -> rusqlite::Result<Vec<String>> {
        let mut refused = refusal(tx, &self.workflow)?;
        if refused.is_none() && super::limits::stopped_by_cap(tx, &self.workflow, now_ms)? {
            refused = Some(Refusal::RunsPerDayReached);
        }
        let words = refused.iter().map(Refusal::to_string).collect();
        if let Some(refused) = refused {
            let _ = self.refused.set(refused);
        }
        Ok(words)
    }

    fn routes(&self, workflow: &str) -> bool {
        workflow == self.workflow
    }
}

/// Why `workflow` takes no note now, if it does not.
fn refusal(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<Option<Refusal>> {
    if super::webhook::pause::paused(tx, workflow)? {
        return Ok(Some(Refusal::WorkflowPaused));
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
        None => Some(NoteReason::NotApproved),
        Some((_, None, _, _)) => Some(NoteReason::NoActiveVersion),
        Some((state, _, _, _)) if state == "disabled" => Some(NoteReason::Retired),
        Some((state, _, _, _)) if state != "enabled" => Some(NoteReason::NotEnabled { state }),
        Some((_, _, Some(persona), _)) if persona == "paused" => Some(NoteReason::PersonaPaused),
        Some((_, _, _, false)) => Some(NoteReason::NotSubscribed),
        Some(_) => None,
    };
    Ok(why.map(|why| Refusal::NoteNotTaken {
        workflow: workflow.to_owned(),
        why,
    }))
}

impl Store {
    /// Installs the owner source and the `owner.note@1` kind when they are not there yet.
    pub(crate) async fn install_owner_note(
        &self,
        kind: StoredDefinition,
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            tx.execute(
                "INSERT INTO source(id,kind) VALUES (?1,'owner') ON CONFLICT(id) DO NOTHING",
                [SOURCE],
            )?;
            tx.execute(
                "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
                 VALUES ('event_kind',?1,?2,?3,?4)
                 ON CONFLICT(target_kind,target_id,version) DO UPDATE SET
                 content_hash=excluded.content_hash, definition=excluded.definition
                 WHERE definition_version.content_hash != excluded.content_hash",
                params![kind.id, KIND_VERSION, kind.hash, kind.text],
            )?;
            Ok(())
        })
        .await
    }

    /// When the note event `event_id` was first admitted, if it was: a retry of the same note
    /// keeps that time, so it is the same event.
    pub(crate) fn note_occurred(&self, event_id: String) -> Result<Option<String>, StoreError> {
        self.read(move |tx| {
            tx.query_row(
                "SELECT occurred FROM event WHERE source_id=?1 AND event_id=?2",
                params![SOURCE, event_id],
                |r| r.get(0),
            )
            .optional()
        })
    }

    /// Why `workflow` takes no note now, if it does not.
    pub(crate) fn note_refusal(&self, workflow: String) -> Result<Option<Refusal>, StoreError> {
        self.read(move |tx| refusal(tx, &workflow))
    }

    /// Admits `event`, a note for `workflow`, through the real admission transaction: one
    /// version-pinned run of that workflow, or the first admission's id when it is already
    /// there, or why the workflow takes no note.
    pub(crate) async fn admit_owner_note(
        &self,
        event: ParsedEvent,
        workflow: String,
        clock: Arc<dyn Clock>,
    ) -> Result<NoteAdmission, StoreError> {
        let proof = SourceProof::internal(SOURCE);
        let refused = Arc::new(OnceLock::new());
        let policy = NotePolicy {
            workflow,
            refused: refused.clone(),
        };
        let admitted = self
            .admit_one(proof, event, clock, Arc::new(policy))
            .await?;
        Ok(match refused.get() {
            Some(refusal) => NoteAdmission::Refused(refusal.clone()),
            None => NoteAdmission::Answered(admitted),
        })
    }
}
