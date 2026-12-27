//! The owner's pause of a workflow, whatever wakes it: the `workflow.paused` flag every trigger
//! and claim reads, and what pausing or resuming would do now.
//!
//! A pause stops nothing already executing and deletes nothing: queued and waiting runs stay as
//! they are until the resume.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use assistant_api::web::WorkflowPause;
use assistant_core::time::cron::{occurrence_text, policy_name};
use assistant_core::time::schedule::CatchUp;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

use super::PAUSED_BACKLOG_LIMIT;
use crate::store::clock::pending_clock_in;
use crate::store::cron::{due_cron, pending_cron_in};
use crate::store::limits::cap_remaining;
use crate::store::{Store, StoreError};

/// The last instant each cron worker scan handled, by workflow and version.
pub(crate) type CronHandled = Arc<Mutex<HashMap<(String, i64), i64>>>;

/// Every writer transaction that admits a trigger's work or advances a schedule reads this one
/// predicate.
pub(crate) fn paused(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<bool> {
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM workflow WHERE id=?1 AND paused=1)",
        [workflow],
        |r| r.get(0),
    )
}

/// Marks a one-shot clock instant of `workflow`'s `version` skipped, so the pending scan never
/// takes it on a later day.
pub(crate) fn record_clock_skip(
    tx: &Transaction<'_>,
    workflow: &str,
    version: i64,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO kv_entry(owner_kind,owner_id,key,size,value)
         VALUES ('clock.skip',?1,?2,1,'1')
         ON CONFLICT(owner_kind,owner_id,key) DO NOTHING",
        params![workflow, version.to_string()],
    )?;
    Ok(())
}

fn active_definition(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<Option<Value>> {
    let text: Option<String> = tx
        .query_row(
            "SELECT v.definition FROM workflow w
               JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id
                 AND v.version=w.active_version
             WHERE w.id=?1",
            [workflow],
            |r| r.get(0),
        )
        .optional()?;
    Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
}

/// What becomes of the events of each of the workflow's triggers while it is paused.
fn trigger_sentences(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<Vec<String>> {
    let subscriptions: Vec<(String, i64)> = tx
        .prepare(
            "SELECT kind, kind_version FROM subscription WHERE workflow_id=?1
             ORDER BY kind, kind_version",
        )?
        .query_map([workflow], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut sentences = Vec::with_capacity(subscriptions.len());
    for (kind, version) in subscriptions {
        sentences.push(match (kind.as_str(), version) {
            (crate::notes::KIND, crate::notes::KIND_VERSION) => {
                "Une note envoyée pendant la pause sera refusée.".to_owned()
            }
            (crate::owner_done::KIND, crate::owner_done::KIND_VERSION) => {
                "Une clôture de tâche pendant la pause sera manquée et ne sera pas rejouée."
                    .to_owned()
            }
            (crate::clock::KIND, crate::clock::KIND_VERSION) => {
                "L'échéance ponctuelle passée pendant la pause s'exécutera une fois à la reprise."
                    .to_owned()
            }
            (crate::webhook::KIND, crate::webhook::KIND_VERSION) => format!(
                "Les nouveaux webhooks sont gardés en file, au plus {PAUSED_BACKLOG_LIMIT} exécutions non terminées. Au-delà, l’expéditeur reçoit un refus temporaire."
            ),
            (crate::cron::KIND, crate::cron::KIND_VERSION) => {
                let catch_up = active_definition(tx, workflow)?
                    .and_then(|value| assistant_core::definitions::validator::cron_schedule(&value))
                    .map_or(CatchUp::One, |schedule| schedule.catch_up);
                let effect = match catch_up {
                    CatchUp::One => "une seule exécution",
                    CatchUp::Every => "chaque échéance manquée, dans la limite habituelle",
                    CatchUp::Skip => "aucune",
                };
                format!(
                    "Les échéances du cron manquées seront rattrapées à la reprise selon catch_up ({} : {effect}).",
                    policy_name(catch_up)
                )
            }
            _ => "Les événements reçus pendant la pause sont gardés et traités à la reprise."
                .to_owned(),
        });
    }
    Ok(sentences)
}

/// The cron occurrences the next scan at `cutoff` would admit, through the computation the cron
/// worker uses, trimmed to what the daily cap leaves room for, and how many the cap will skip.
fn due_cron_occurrences(
    tx: &Transaction<'_>,
    workflow: &str,
    cutoff: i64,
    cron_handled: &CronHandled,
) -> rusqlite::Result<(Vec<String>, usize)> {
    let Some(pending) = pending_cron_in(tx, Some(workflow))?.into_iter().next() else {
        return Ok((Vec::new(), 0));
    };
    let remembered = cron_handled
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&(pending.workflow.clone(), pending.version))
        .copied();
    let Some(computed) = due_cron(&pending, remembered, cutoff) else {
        return Ok((Vec::new(), 0));
    };
    let mut occurrences: Vec<String> = computed.due.runs.into_iter().map(occurrence_text).collect();
    let total = occurrences.len();
    if let Some(remaining) = cap_remaining(tx, workflow, cutoff)? {
        occurrences.truncate(usize::try_from(remaining).unwrap_or(usize::MAX));
    }
    let skipped = total - occurrences.len();
    Ok((occurrences, skipped))
}

/// What the owner is told of `workflow` at `cutoff`; `None` when no such workflow exists.
fn view(
    tx: &Transaction<'_>,
    workflow: &str,
    cutoff: i64,
    cron_handled: &CronHandled,
) -> rusqlite::Result<Option<WorkflowPause>> {
    let found: Option<(bool, bool, i64, i64)> = tx
        .query_row(
            "SELECT w.paused,
               EXISTS(SELECT 1 FROM persona p WHERE p.id=w.persona_id AND p.state='paused'),
               (SELECT count(*) FROM run r WHERE r.workflow_id=w.id AND r.state='running'),
               (SELECT count(*) FROM run r WHERE r.workflow_id=w.id AND r.state IN ('queued','waiting'))
             FROM workflow w WHERE w.id=?1",
            [workflow],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((paused, persona_paused, running, waiting)) = found else {
        return Ok(None);
    };
    let mut sentences = Vec::new();
    let mut catch_up = Vec::new();
    if paused {
        sentences.push(match waiting {
            0 => "Aucune exécution n’attend la reprise.".to_owned(),
            n => format!("{n} exécution(s) en attente repartiront à la reprise."),
        });
        if running > 0 {
            sentences.push(format!("{running} exécution(s) sont encore en cours."));
        }
        catch_up.extend(
            pending_clock_in(tx, Some(workflow))?
                .into_iter()
                .filter(|pending| {
                    assistant_core::input::instant_ms(&pending.at).is_some_and(|due| due <= cutoff)
                })
                .map(|pending| pending.at),
        );
        let (occurrences, skipped) = due_cron_occurrences(tx, workflow, cutoff, cron_handled)?;
        catch_up.extend(occurrences);
        if skipped > 0 {
            sentences.push(format!(
                "{skipped} échéance(s) ignorée(s) : plafond quotidien atteint"
            ));
        }
        if persona_paused {
            sentences.push(
                "Son persona est en pause : rien ne partira avant qu’il reprenne.".to_owned(),
            );
        }
    } else {
        sentences.push(match running {
            0 => "Aucune exécution n’est en cours.".to_owned(),
            n => format!(
                "{n} exécution(s) en cours iront au bout : la pause ne les arrête pas, elles peuvent encore appeler des outils et coûter."
            ),
        });
        if waiting > 0 {
            sentences.push(format!(
                "{waiting} exécution(s) en file ou en attente ne repartiront qu’à la reprise."
            ));
        }
        sentences.extend(trigger_sentences(tx, workflow)?);
    }
    Ok(Some(WorkflowPause {
        paused,
        sentences,
        catch_up,
    }))
}

impl Store {
    pub(crate) fn workflow_pause(
        &self,
        workflow: &str,
        cutoff: i64,
        cron_handled: &CronHandled,
    ) -> Result<Option<WorkflowPause>, StoreError> {
        self.read(|tx| view(tx, workflow, cutoff, cron_handled))
    }

    /// Pauses or resumes `workflow` and reads it back in the same transaction.
    pub(crate) async fn set_workflow_paused(
        &self,
        workflow: String,
        paused: bool,
        cutoff: i64,
        cron_handled: CronHandled,
    ) -> Result<Option<WorkflowPause>, StoreError> {
        self.write(move |tx| {
            tx.execute(
                "UPDATE workflow SET paused=?2 WHERE id=?1",
                params![workflow, paused],
            )?;
            view(tx, &workflow, cutoff, &cron_handled)
        })
        .await
    }
}
