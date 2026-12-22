//! The owner's notes as events: the owner source and the `owner.note@1` kind, installed in every
//! home, and the admission of one note for one named workflow through the real admission
//! transaction. The workflow must be enabled, at an active version, subscribed to the kind, its
//! persona not paused, and the workflow itself not paused: a paused workflow refuses with
//! `workflow_paused`. The run is that workflow's alone, never another subscriber's.
#![allow(clippy::disallowed_macros)]

use std::sync::{Arc, Mutex};

use assistant_api::input::Admission;
use rusqlite::{OptionalExtension, Transaction, params};

use super::admission::{BatchError, Policy, SourceProof};
use super::demo::{StoredDefinition, pinned_allowance_ms};
use super::{Store, StoreError};
use crate::admission::ParsedEvent;
use crate::notes::{KIND, KIND_VERSION, SOURCE};
use crate::ports::clock::Clock;

/// Admits the owner's note for `workflow` alone.
struct NotePolicy {
    workflow: String,
}

impl Policy for NotePolicy {
    fn recheck(&self, _: &Transaction<'_>, proof: &SourceProof, _: i64) -> rusqlite::Result<bool> {
        Ok(proof.source_id == SOURCE
            && proof.credential_id == SOURCE
            && proof.credential_version == 1)
    }

    fn accepts_new(
        &self,
        tx: &Transaction<'_>,
        _: &str,
        _: &ParsedEvent,
        now_ms: i64,
    ) -> rusqlite::Result<Vec<String>> {
        let mut errors: Vec<String> = refusal(tx, &self.workflow)?.into_iter().collect();
        if errors.is_empty() && super::webhook::pause::cap_reached(tx, &self.workflow, now_ms)? {
            super::webhook::pause::record_cap_hit(tx, &self.workflow, now_ms)?;
            errors.push(super::webhook::pause::RUNS_PER_DAY_REACHED.into());
        }
        Ok(errors)
    }

    fn allowance_ms(&self, tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<i64> {
        pinned_allowance_ms(tx, workflow)
    }

    fn routes(&self, workflow: &str) -> bool {
        workflow == self.workflow
    }
}

/// Why `workflow` takes no note now, if it does not.
fn refusal(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<Option<String>> {
    if super::webhook::pause::paused(tx, workflow)? {
        return Ok(Some("workflow_paused".into()));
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
    Ok(match row {
        None => Some(format!(
            "no approved workflow {workflow}: it is unknown, or its card waits for the owner"
        )),
        Some((_, None, _, _)) => Some(format!("{workflow} has no active version")),
        Some((state, _, _, _)) if state == "disabled" => {
            Some(format!("{workflow} is retired by its owner"))
        }
        Some((state, _, _, _)) if state != "enabled" => {
            Some(format!("{workflow} is {state}, not enabled"))
        }
        Some((_, _, Some(persona), _)) if persona == "paused" => {
            Some(format!("the persona of {workflow} is paused"))
        }
        Some((_, _, _, false)) => Some(format!(
            "{workflow} does not subscribe to {KIND}@{KIND_VERSION}"
        )),
        Some(_) => None,
    })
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
    pub(crate) fn note_refusal(&self, workflow: String) -> Result<Option<String>, StoreError> {
        self.read(move |tx| refusal(tx, &workflow))
    }

    /// Admits `event`, a note for `workflow`, through the real admission transaction: one
    /// version-pinned run of that workflow, or the first admission's id when it is already
    /// there.
    pub(crate) async fn admit_owner_note(
        &self,
        event: ParsedEvent,
        workflow: String,
        clock: Arc<dyn Clock>,
    ) -> Result<Admission<String>, StoreError> {
        let outcome = Arc::new(Mutex::new(None));
        let captured = outcome.clone();
        let proof = SourceProof {
            source_id: SOURCE.into(),
            credential_id: SOURCE.into(),
            credential_version: 1,
            signed_at_seconds: None,
        };
        self.admit_batch(
            proof,
            vec![event],
            clock,
            Arc::new(NotePolicy { workflow }),
            move |outcomes| {
                *captured.lock().expect("not poisoned") = outcomes.first().cloned();
            },
        )
        .await
        .map_err(|error| match error {
            BatchError::Store(error) => error,
            BatchError::Clock(_) => StoreError::Input("the clock is out of range"),
            BatchError::DiskFloor(_) => StoreError::Input("too little disk space to admit"),
        })?;
        let outcome = outcome.lock().expect("not poisoned").take();
        outcome.ok_or(StoreError::Input("admission returned no outcome"))
    }
}
