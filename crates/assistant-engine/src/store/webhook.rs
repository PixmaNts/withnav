//! The home's webhook source in the store: its offline provisioning, its owner's stop, what its
//! status shows, the check a proposed or approved workflow bound to it must pass, and the
//! admission of one of its events through the real admission transaction.
//!
//! Every decision about the source is made inside a writer transaction from its row as that
//! transaction reads it: a stop, a replacement and an admission are serialized, so an attempt
//! that loses the race to a stop neither admits an event nor gets a duplicate acknowledgement.
#![allow(clippy::disallowed_macros)]

use std::sync::Arc;

use assistant_api::web::Diagnostic;
use assistant_core::definitions::validator;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

use super::admission::{
    Boundary, Outcome as Identity, Policy, SourceProof, check_boundary, persist_new,
    resolve_identity,
};
use super::demo::{StoredDefinition, pinned_allowance_ms};
use super::{Store, StoreError};
use crate::admission::ParsedEvent;
use crate::ports::clock::Clock;
use crate::webhook::{
    Configuration, KIND, KIND_VERSION, SOURCE, SOURCE_KIND, SourceState, kind_ref, same_verifier,
};

/// The source as its row holds it, with whether its target is approved for its generation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SourceView {
    pub(crate) generation: i64,
    pub(crate) workflow: String,
    pub(crate) state: SourceState,
    /// The target workflow's active version names this source at this generation as its only
    /// subscription.
    pub(crate) approved: bool,
    /// Events admitted from this source, every generation included.
    pub(crate) events: i64,
}

/// What provisioning did.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Provisioned {
    /// The source is active at this generation, bound to its target.
    Done { generation: i64 },
    /// A source is provisioned already and no replacement was asked: nothing changed.
    Exists,
    /// The target is an existing workflow: only a new workflow can be approved for the source.
    WorkflowExists,
}

/// What the owner's stop did.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Stop {
    /// Stopped now, or already stopped at that generation: the source as it is.
    Stopped(SourceView),
    /// The source is at another generation than the one the owner saw.
    GenerationChanged(SourceView),
    /// No source is provisioned.
    Missing,
}

/// What one of the source's requests came to, decided in the admission transaction.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    Admitted(i64),
    Duplicate(i64),
    Conflict,
    /// No active source with this verifier and an approved target: the same answer for a wrong
    /// token, a stopped or replaced source and a target not approved yet.
    Unauthorized,
    Invalid(Vec<String>),
    /// The admission boundary refused for now (disk floor, database identity, clock).
    Unavailable,
}

fn configuration(tx: &Transaction<'_>) -> rusqlite::Result<Option<Configuration>> {
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT kind, configuration FROM source WHERE id=?1",
            [SOURCE],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(row
        .filter(|(kind, _)| kind == SOURCE_KIND)
        .and_then(|(_, text)| Configuration::parse(&text)))
}

/// Whether `workflow`'s active version names this source at `generation` as its only
/// subscription. The version's text is read as JSON here, never by SQLite, so a legacy row that
/// is not JSON is simply not approved.
fn approved(tx: &Transaction<'_>, workflow: &str, generation: i64) -> rusqlite::Result<bool> {
    let definition: Option<String> = tx
        .query_row(
            "SELECT v.definition FROM workflow w
               JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id
                 AND v.version=w.active_version
               JOIN subscription s ON s.workflow_id=w.id AND s.kind=?2 AND s.kind_version=?3
             WHERE w.id=?1",
            params![workflow, KIND, KIND_VERSION],
            |r| r.get(0),
        )
        .optional()?;
    Ok(definition
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| validator::webhook_binding(&value))
        .is_some_and(|(source, bound)| source == SOURCE && bound == generation))
}

fn view(tx: &Transaction<'_>, configuration: Configuration) -> rusqlite::Result<SourceView> {
    let approved = approved(tx, &configuration.workflow, configuration.generation)?;
    let events: i64 = tx.query_row(
        "SELECT COUNT(*) FROM event WHERE source_id=?1",
        [SOURCE],
        |r| r.get(0),
    )?;
    Ok(SourceView {
        generation: configuration.generation,
        workflow: configuration.workflow,
        state: configuration.state,
        approved,
        events,
    })
}

fn install_kind(tx: &Transaction<'_>, kind: &StoredDefinition) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
         VALUES ('event_kind',?1,?2,?3,?4) ON CONFLICT DO NOTHING",
        params![kind.id, KIND_VERSION, kind.hash, kind.text],
    )?;
    Ok(())
}

/// A `webhook.wake@1` subscription names this home's source, active, at its current
/// generation, provisioned for exactly the workflow being stored or activated: checked in the
/// transaction that stores or activates the version, so a source stopped, replaced or bound to
/// another workflow since the owner read the card is never approved.
pub(super) fn source_binding_checks(
    tx: &Transaction<'_>,
    value: &Value,
) -> rusqlite::Result<Vec<Diagnostic>> {
    let subscribed = value["subscribe"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|subscription| subscription["event"] == kind_ref().as_str());
    if !subscribed {
        return Ok(Vec::new());
    }
    let refused = |code: &str, message: &str| {
        Ok(vec![Diagnostic {
            code: code.into(),
            path: "/subscribe/0".into(),
            step_id: None,
            message: message.into(),
        }])
    };
    // The validator refuses any other shape; this keeps a missing binding a refusal here too.
    let Some((source, generation)) = validator::webhook_binding(value) else {
        return refused("invalid_source_binding", "no source and generation named");
    };
    let Some(configuration) = configuration(tx)?.filter(|_| source == SOURCE) else {
        return refused(
            "unknown_source",
            &format!("no webhook source {source:?} is provisioned"),
        );
    };
    if configuration.state != SourceState::Active {
        return refused(
            "source_stopped",
            "the webhook source is stopped; only a new provisioning, with a new generation, can be approved",
        );
    }
    if configuration.generation != generation {
        return refused(
            "source_generation_changed",
            &format!(
                "the webhook source is at generation {}, not {generation}: it was replaced since it was read",
                configuration.generation
            ),
        );
    }
    let id = value["id"].as_str().unwrap_or_default();
    if configuration.workflow != id {
        return refused(
            "source_target_mismatch",
            &format!(
                "the webhook source was provisioned for workflow {:?}, not {id:?}",
                configuration.workflow
            ),
        );
    }
    Ok(Vec::new())
}

/// Admits an event of the source for its one target, after the transaction found the verifier
/// current, the source active and the target approved at that generation.
struct WebhookPolicy {
    verifier: String,
    workflow: String,
}

impl Policy for WebhookPolicy {
    fn recheck(&self, tx: &Transaction<'_>, proof: &SourceProof, _: i64) -> rusqlite::Result<bool> {
        let Some(configuration) = configuration(tx)? else {
            return Ok(false);
        };
        Ok(proof.source_id == SOURCE
            && proof.credential_id == SOURCE
            && configuration.state == SourceState::Active
            && configuration.generation == proof.credential_version
            && configuration.workflow == self.workflow
            && same_verifier(&configuration.verifier, &self.verifier)
            && approved(tx, &configuration.workflow, configuration.generation)?)
    }

    fn accepts_new(
        &self,
        _: &Transaction<'_>,
        _: &str,
        event: &ParsedEvent,
        _: i64,
    ) -> rusqlite::Result<Vec<String>> {
        let envelope = event.envelope();
        Ok(crate::webhook::new_event_errors(
            &envelope.kind,
            &envelope.payload,
            envelope.evidence.is_some(),
        ))
    }

    fn allowance_ms(&self, tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<i64> {
        pinned_allowance_ms(tx, workflow)
    }

    fn routes(&self, workflow: &str) -> bool {
        workflow == self.workflow
    }
}

/// Why provisioning `workflow` is refused now, before anything is written, or the generation
/// the source has (0 when none): a target that is already a workflow (it can never be approved
/// again: an existing workflow is never modified), or a source already there without
/// `replace`. A refusal leaves the source, its verifier and its binding as they are.
fn provision_refusal(
    tx: &Transaction<'_>,
    workflow: &str,
    replace: bool,
) -> rusqlite::Result<Result<i64, Provisioned>> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM workflow WHERE id=?1)",
        [workflow],
        |r| r.get(0),
    )?;
    if exists {
        return Ok(Err(Provisioned::WorkflowExists));
    }
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT kind, configuration FROM source WHERE id=?1",
            [SOURCE],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(match &row {
        None => Ok(0),
        Some(_) if !replace => Err(Provisioned::Exists),
        Some((kind, text)) => match Configuration::parse(text) {
            Some(configuration) if kind == SOURCE_KIND => Ok(configuration.generation),
            // A row this engine did not write as a webhook source is never taken over.
            _ => Err(Provisioned::Exists),
        },
    })
}

/// How many runs of a paused workflow may be not yet finished (held, queued, running or
/// waiting, whatever started them) before a new webhook event is refused for now. A provisional
/// bound, not measured: it caps what a resume can start at once. Runs already above it are kept,
/// never removed; only new admissions are refused.
const PAUSED_BACKLOG_LIMIT: i64 = 100;

/// The pause control of `workflow`: `None` without a row (the workflow's earlier behavior), else
/// whether it is paused and its admission watermark.
fn pause_control(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<Option<(bool, i64)>> {
    tx.query_row(
        "SELECT paused, admission_watermark FROM workflow_pause_control WHERE workflow_id=?1",
        [workflow],
        |r| Ok((r.get::<_, i64>(0)? == 1, r.get(1)?)),
    )
    .optional()
}

/// Stores a new event of a paused workflow as one queued run pinned to its active version, its
/// claim kept back by the pause, and advances the watermark that dates admissions made during
/// the pause. Refused for now, with nothing written, when the backlog is full or the workflow
/// cannot pin a run (not enabled, no active version): a paused workflow never gains a held run
/// without a version. Any failure after a write is an error, so the caller's transaction rolls
/// the event, its run and the watermark back together.
fn admit_paused(
    tx: &Transaction<'_>,
    proof: &SourceProof,
    event: &ParsedEvent,
    now: i64,
    policy: &WebhookPolicy,
    watermark: i64,
) -> rusqlite::Result<Outcome> {
    let backlog: i64 = tx.query_row(
        "SELECT count(*) FROM run WHERE workflow_id=?1 AND state IN ('held','queued','running','waiting')",
        [&policy.workflow],
        |r| r.get(0),
    )?;
    if backlog >= PAUSED_BACKLOG_LIMIT {
        return Ok(Outcome::Unavailable);
    }
    let active: Option<i64> = tx
        .query_row(
            "SELECT active_version FROM workflow WHERE id=?1 AND state='enabled'",
            [&policy.workflow],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let Some(active) = active else {
        return Ok(Outcome::Unavailable);
    };
    // Read before the insert so the stored run is checked against it: a run missing, silently
    // dropped (a trigger's RAISE(IGNORE)) or stored with another allowance is an error, never an
    // acknowledgement.
    let allowance = policy.allowance_ms(tx, &policy.workflow)?;
    let id = persist_new(tx, proof, event, now, policy, false)?;
    let (runs, pinned): (i64, i64) = tx.query_row(
        "SELECT count(*), count(*) FILTER (WHERE workflow_id=?2 AND state='queued'
           AND definition_version=?3 AND claim_owner IS NULL AND remaining_allowance_ms=?4)
         FROM run WHERE event_admission_id=?1",
        params![id, policy.workflow, active, allowance],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if (runs, pinned) != (1, 1) {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    let next = watermark
        .checked_add(1)
        .ok_or(rusqlite::Error::IntegralValueOutOfRange(0, watermark))?;
    let changed = tx.execute(
        "UPDATE workflow_pause_control SET admission_watermark=?1
         WHERE workflow_id=?2 AND paused=1 AND admission_watermark=?3",
        params![next, policy.workflow, watermark],
    )?;
    if changed != 1 {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    Ok(Outcome::Admitted(id))
}

fn admit_webhook_within(
    tx: &Transaction<'_>,
    boundary: &Boundary,
    verifier: String,
    event: ParsedEvent,
    clock: &dyn Clock,
) -> rusqlite::Result<Outcome> {
    let Some(configuration) = configuration(tx)? else {
        return Ok(Outcome::Unauthorized);
    };
    let now = match crate::run::clock_ms(clock) {
        Ok(now) => now,
        Err(_) => return Ok(Outcome::Unavailable),
    };
    let proof = SourceProof {
        source_id: SOURCE.into(),
        credential_id: SOURCE.into(),
        credential_version: configuration.generation,
        signed_at_seconds: None,
    };
    let policy = WebhookPolicy {
        verifier,
        workflow: configuration.workflow,
    };
    // The disk floor and database identity come first, before duplicates are resolved.
    if check_boundary(tx, boundary).is_err() {
        return Ok(Outcome::Unavailable);
    }
    Ok(match resolve_identity(tx, &proof, &event, now, &policy)? {
        Identity::Unauthorized => Outcome::Unauthorized,
        Identity::InvalidNew(errors) => Outcome::Invalid(errors),
        Identity::Duplicate(id) => Outcome::Duplicate(id),
        Identity::Conflict(_) => Outcome::Conflict,
        Identity::NewIdentity => {
            // A retired workflow refuses a new event as a stopped source does; the retry of one
            // admitted before is still answered as a duplicate above.
            let retired: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM workflow WHERE id=?1 AND state='disabled')",
                [&policy.workflow],
                |r| r.get(0),
            )?;
            if retired {
                Outcome::Unauthorized
            } else if super::webhook::pause::cap_reached(tx, &policy.workflow, now)? {
                super::webhook::pause::record_cap_hit(tx, &policy.workflow, now)?;
                Outcome::Unavailable
            } else {
                match pause_control(tx, &policy.workflow)? {
                    Some((true, watermark)) => {
                        admit_paused(tx, &proof, &event, now, &policy, watermark)?
                    }
                    None | Some((false, _)) => {
                        Outcome::Admitted(persist_new(tx, &proof, &event, now, &policy, true)?)
                    }
                }
            }
        }
        // Identity resolution never stores; reaching this would mean it did.
        Identity::Admitted(_) => return Err(rusqlite::Error::InvalidQuery),
    })
}

impl Store {
    /// [`Store::provision_webhook`]'s refusal, read without writing: lets the offline command
    /// refuse before it mints or writes any token. The write checks again.
    pub(crate) fn webhook_provision_refusal(
        &self,
        workflow: String,
        replace: bool,
    ) -> Result<Option<Provisioned>, StoreError> {
        self.read(move |tx| Ok(provision_refusal(tx, &workflow, replace)?.err()))
    }

    /// Provisions the home's webhook source for new workflow `workflow`, with `verifier` the
    /// SHA-256 of its token: active at generation 1, or, with `replace`, at the next generation
    /// of the one there, whose token and approval then admit nothing more. Installs the
    /// `webhook.wake@1` kind in the same transaction.
    pub(crate) async fn provision_webhook(
        &self,
        workflow: String,
        verifier: String,
        replace: bool,
        kind: StoredDefinition,
    ) -> Result<Provisioned, StoreError> {
        self.write(move |tx| {
            let previous = match provision_refusal(tx, &workflow, replace)? {
                Ok(previous) => previous,
                Err(refused) => return Ok(refused),
            };
            let generation = previous
                .checked_add(1)
                .ok_or(rusqlite::Error::IntegralValueOutOfRange(0, previous))?;
            let configuration = Configuration {
                kind: kind_ref(),
                generation,
                workflow: workflow.clone(),
                verifier: verifier.clone(),
                state: SourceState::Active,
            };
            tx.execute(
                "INSERT INTO source(id,kind,configuration) VALUES (?1,?2,?3)
                 ON CONFLICT(id) DO UPDATE SET configuration=excluded.configuration",
                params![SOURCE, SOURCE_KIND, configuration.text()],
            )?;
            install_kind(tx, &kind)?;
            Ok(Provisioned::Done { generation })
        })
        .await
    }

    /// The verifier of the source while it is active: what a request's token is first compared
    /// with, before its body is read. The admission transaction checks it again.
    pub(crate) fn webhook_verifier(&self) -> Result<Option<String>, StoreError> {
        self.read(|tx| {
            Ok(configuration(tx)?
                .filter(|c| c.state == SourceState::Active)
                .map(|c| c.verifier))
        })
    }

    /// The source, if one is provisioned.
    pub(crate) fn webhook_source(&self) -> Result<Option<SourceView>, StoreError> {
        self.read(|tx| configuration(tx)?.map(|c| view(tx, c)).transpose())
    }

    /// Stops the source, if it is at `generation`: no event is admitted, and no duplicate
    /// acknowledged, from then on. Runs already admitted keep going. Already stopped is the same
    /// answer.
    pub(crate) async fn stop_webhook(&self, generation: i64) -> Result<Stop, StoreError> {
        self.write(move |tx| {
            let Some(mut configuration) = configuration(tx)? else {
                return Ok(Stop::Missing);
            };
            if configuration.generation != generation {
                return Ok(Stop::GenerationChanged(view(tx, configuration)?));
            }
            if configuration.state != SourceState::Stopped {
                configuration.state = SourceState::Stopped;
                tx.execute(
                    "UPDATE source SET configuration=?2 WHERE id=?1",
                    params![SOURCE, configuration.text()],
                )?;
            }
            Ok(Stop::Stopped(view(tx, configuration)?))
        })
        .await
    }

    /// Admits `event` presented with a token whose SHA-256 is `verifier`, at the clock's time:
    /// the verifier, the source's state and generation, and its target's approval are read in
    /// the admission transaction itself, before identity resolution.
    pub(crate) async fn admit_webhook(
        &self,
        verifier: String,
        event: ParsedEvent,
        clock: Arc<dyn Clock>,
    ) -> Result<Outcome, StoreError> {
        let boundary = self.admission_boundary();
        self.write(move |tx| admit_webhook_within(tx, &boundary, verifier, event, clock.as_ref()))
            .await
    }
}

pub(crate) mod pause;
#[cfg(test)]
mod tests;
