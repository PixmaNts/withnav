//! A retired workflow (`workflow.state='disabled'`) starts no new run, whatever its trigger:
//! nothing is admitted for it and no event is kept to be replayed, while runs already admitted
//! finish and its history, versions and settings stay. Only the owner retires a workflow or
//! brings it back. Coming back marks the schedule's passed occurrences skipped, so nothing
//! catches up. Each change is journalled in `change_log` in the same transaction.
#![allow(clippy::disallowed_macros)]

use std::sync::Arc;

use assistant_api::web::{WorkflowRetirement, WorkflowRetirementRequest};
use assistant_core::definitions::blocks;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

use super::definitions::Host;
use super::{Store, StoreError};
use crate::engine::{WorkflowRetirementAction as Action, WorkflowRetirementOutcome as Outcome};
use crate::ports::clock::Clock;

struct Facts {
    state: String,
    active_version: Option<i64>,
    persona: Option<String>,
    failure_streak: i64,
    definition: Value,
    paused: bool,
    persona_paused: bool,
    /// The active version's clock instant started its run.
    clock_ran: bool,
    /// The active version's clock instant was marked never to run.
    clock_skipped: bool,
}

impl Facts {
    /// Whether coming back leaves the workflow invalidated: nothing of it starts again.
    fn returns_invalid(&self) -> bool {
        self.failure_streak >= 3
    }

    /// Whether a pause, the workflow's or its persona's, keeps new work from starting.
    fn held(&self) -> bool {
        self.paused || self.persona_paused
    }
}

fn facts(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<Option<Facts>> {
    let facts = tx
        .query_row(
            "SELECT w.state, w.active_version, w.persona_id, w.failure_streak, v.definition,
                EXISTS(SELECT 1 FROM event e WHERE e.source_id='clock'
                  AND e.event_id='once:' || w.id || ':' || w.active_version),
                EXISTS(SELECT 1 FROM kv_entry k WHERE k.owner_kind='clock.skip'
                  AND k.owner_id=w.id AND k.key=CAST(w.active_version AS TEXT))
             FROM workflow w LEFT JOIN definition_version v ON v.target_kind='workflow'
               AND v.target_id=w.id AND v.version=w.active_version
             WHERE w.id=?1",
            [workflow],
            |r| {
                Ok(Facts {
                    state: r.get(0)?,
                    active_version: r.get(1)?,
                    persona: r.get(2)?,
                    failure_streak: r.get(3)?,
                    definition: r
                        .get::<_, Option<String>>(4)?
                        .and_then(|text| serde_json::from_str(&text).ok())
                        .unwrap_or(Value::Null),
                    paused: false,
                    persona_paused: false,
                    clock_ran: r.get(5)?,
                    clock_skipped: r.get(6)?,
                })
            },
        )
        .optional()?;
    let Some(mut facts) = facts else {
        return Ok(None);
    };
    facts.paused = super::webhook::pause::paused(tx, workflow)?;
    if let Some(persona) = &facts.persona {
        facts.persona_paused = super::persona::paused(tx, persona)?;
    }
    Ok(Some(facts))
}

fn count(tx: &Transaction<'_>, workflow: &str, states: &str) -> rusqlite::Result<i64> {
    tx.query_row(
        &format!("SELECT count(*) FROM run WHERE workflow_id=?1 AND state IN ({states})"),
        [workflow],
        |r| r.get(0),
    )
}

/// Ends the runs of `workflow` in `states` that no worker holds, as cancelled: their pending
/// cards are withdrawn and the run a waiting one had called is asked to stop.
fn cancel_runs(
    tx: &Transaction<'_>,
    workflow: &str,
    states: &str,
    now_ms: i64,
) -> rusqlite::Result<()> {
    let runs: Vec<(String, Option<String>)> = tx
        .prepare(&format!(
            "SELECT id, next_node FROM run WHERE workflow_id=?1 AND state IN ({states})
             ORDER BY admission_sequence, id"
        ))?
        .query_map([workflow], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (run, node) in runs {
        tx.execute(
            "UPDATE run SET state='cancelled', claim_owner=NULL, claim_expiry=NULL,
               wait_reason=NULL, finished_at=?2,
               finished_sequence=(SELECT COALESCE(MAX(finished_sequence),0)+1 FROM run)
             WHERE id=?1",
            params![run, now_ms],
        )?;
        let cards: Vec<String> = tx
            .prepare(
                "UPDATE card SET state='withdrawn' WHERE run_id=?1 AND state='pending'
                 RETURNING id",
            )?
            .query_map([&run], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for card in cards {
            super::cards::record_withdrawal(tx, &card, "run_cancelled")?;
        }
        if let Some(node) = node {
            super::calls::cancel_linked_child(tx, &run, &node)?;
        }
    }
    Ok(())
}

/// Asks each running run of `workflow` to stop at its next step.
fn stop_running(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<()> {
    tx.execute(
        "UPDATE run SET cancel_requested=1 WHERE workflow_id=?1 AND state='running'",
        [workflow],
    )?;
    Ok(())
}

/// Ends the unfinished runs of a retired workflow that three failures invalidated: it would have
/// stopped executing them had it been in service.
pub(super) fn end_invalidated(
    tx: &Transaction<'_>,
    workflow: &str,
    now_ms: i64,
) -> rusqlite::Result<()> {
    cancel_runs(tx, workflow, "'held','queued','waiting'", now_ms)?;
    stop_running(tx, workflow)
}

/// The action the workflow's state offers.
fn offered(facts: &Facts) -> Action {
    if facts.state == "disabled" {
        Action::Restore
    } else {
        Action::Retire
    }
}

/// The confirmation's code, and a sentence naming what is missing when the code cannot.
type Refusal = (&'static str, Option<String>);

/// Why `action` is refused on the workflow as it is now.
fn refusal(
    tx: &Transaction<'_>,
    workflow: &str,
    facts: &Facts,
    action: Action,
    host: &Host,
) -> rusqlite::Result<Option<Refusal>> {
    Ok(match action {
        Action::Retire if facts.state == "disabled" => Some(("already_retired", None)),
        // The pause would keep the unfinished runs from ever ending, and a retired workflow
        // cannot be resumed.
        Action::Retire
            if facts.paused && count(tx, workflow, "'queued','running','waiting'")? > 0 =>
        {
            Some(("paused_with_waiting_runs", None))
        }
        Action::Retire => None,
        Action::Restore if facts.state != "disabled" => Some(("not_retired", None)),
        Action::Restore => return_refusal(tx, facts, host)?,
    })
}

/// What the active version needs to run again and no longer exists.
fn return_refusal(
    tx: &Transaction<'_>,
    facts: &Facts,
    host: &Host,
) -> rusqlite::Result<Option<Refusal>> {
    if let Some(persona) = &facts.persona {
        let recorded: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM persona WHERE id=?1)",
            [persona],
            |r| r.get(0),
        )?;
        if !recorded || !host.personas.contains(persona) {
            return Ok(Some(("persona_missing", None)));
        }
    }
    let gone = super::persona::assignees(&facts.definition["steps"])
        .into_iter()
        .filter_map(|assignee| assignee.strip_prefix("persona:").map(str::to_owned))
        .find(|id| !host.personas.contains(id));
    if let Some(id) = gone {
        return Ok(Some((
            "assignee_missing",
            Some(format!(
                "Une étape assigne une tâche au persona « {id} », qui n’existe plus."
            )),
        )));
    }
    let mut missing = super::definitions::missing_capabilities(&facts.definition, host);
    for callee in super::grants::callees(&facts.definition) {
        let in_service: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM workflow WHERE id=?1 AND state='enabled')",
            [&callee],
            |r| r.get(0),
        )?;
        if !in_service {
            missing.push(format!("le workflow {callee}, qui n’est pas en service"));
        }
    }
    Ok((!missing.is_empty()).then(|| {
        (
            "capability_missing",
            Some(format!(
                "La version active a besoin de ce qui n’est plus disponible : {}.",
                missing.join(", ")
            )),
        )
    }))
}

/// The workflows whose active version calls `callee`, as a step or as an agent's tool, and may
/// still run it: those in service, and retired ones with a run not finished.
fn callers(tx: &Transaction<'_>, callee: &str) -> rusqlite::Result<Vec<String>> {
    let tool = format!("workflow:{callee}");
    let rows = tx
        .prepare(
            "SELECT w.id, v.definition FROM workflow w
             JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id
               AND v.version=w.active_version
             WHERE w.id<>?1 AND (w.state<>'disabled' OR EXISTS(SELECT 1 FROM run r
               WHERE r.workflow_id=w.id AND r.state IN ('queued','running','waiting')))
             ORDER BY w.id",
        )?
        .query_map([callee], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .filter(|(_, text)| {
            let definition: Value = serde_json::from_str(text).unwrap_or(Value::Null);
            blocks::all(&definition["steps"]).into_iter().any(|step| {
                step.pointer("/call/workflow").and_then(Value::as_str) == Some(callee)
                    || step
                        .pointer("/agent/tools")
                        .and_then(Value::as_array)
                        .is_some_and(|tools| tools.iter().any(|t| t.as_str() == Some(&tool)))
            })
        })
        .map(|(id, _)| id)
        .collect())
}

/// The personas holding an execute right on the workflow now.
fn runners(tx: &Transaction<'_>, workflow: &str, now_ms: i64) -> rusqlite::Result<Vec<String>> {
    tx.prepare(
        "SELECT DISTINCT g.holder_id FROM grant_right g JOIN workflow w ON w.id=g.target_id
         WHERE g.holder_kind='persona' AND g.target_kind='workflow' AND g.target_id=?1
           AND g.right_name='execute' AND g.definition_version=w.active_version
           AND g.revoked_at IS NULL AND (g.expires_at IS NULL OR g.expires_at>?2)
         ORDER BY g.holder_id",
    )?
    .query_map(params![workflow, now_ms], |r| r.get(0))?
    .collect()
}

/// What the workflow's triggers do once it is retired, or when it comes back.
fn trigger_sentences(facts: &Facts, action: Action, now_ms: i64) -> Vec<String> {
    use assistant_core::definitions::validator as definitions;
    let mut sentences = Vec::new();
    // An invalidated workflow starts nothing again, whatever its trigger.
    if action == Action::Restore && facts.returns_invalid() {
        return sentences;
    }
    if let Some((at, at_ms)) = definitions::clock_instant(&facts.definition) {
        let passed = format!("Son instant prévu, {at}, est passé : il ne partira pas.");
        sentences.push(if facts.clock_ran {
            format!("Il a déjà été lancé à son instant prévu, {at} : il ne repartira pas.")
        } else if facts.clock_skipped {
            passed
        } else {
            match action {
                Action::Retire => format!("Son instant prévu, {at}, ne le lancera pas."),
                Action::Restore if at_ms <= now_ms => passed,
                Action::Restore if facts.held() => {
                    format!(
                        "Son instant prévu est {at} : rien ne partira avant la fin de la pause."
                    )
                }
                Action::Restore => format!("Il partira à son instant prévu, {at}."),
            }
        });
    }
    if let Some(schedule) = definitions::cron_schedule(&facts.definition) {
        let schedule = crate::cron::sentence(&schedule);
        sentences.push(match action {
            Action::Retire => format!("Sa planification ({schedule}) ne le lancera plus."),
            Action::Restore if facts.held() => format!(
                "Sa planification ({schedule}) ne s’appliquera de nouveau qu’après la pause."
            ),
            Action::Restore => {
                format!("Il repartira à la prochaine occurrence de sa planification ({schedule}).")
            }
        });
    }
    if action == Action::Restore {
        return sentences;
    }
    if definitions::webhook_binding(&facts.definition).is_some() {
        sentences.push(
            "Sa source webhook reste en place : pendant le retrait, l’émetteur reçoit un refus (401), comme pour une source arrêtée. Un émetteur peut alors cesser d’envoyer définitivement ; s’il réessaie, son événement sera accepté après la remise en service."
                .into(),
        );
    } else if let Some((task, _)) = definitions::owner_done_binding(&facts.definition) {
        sentences.push(format!(
            "Si vous terminez la tâche {task} pendant le retrait, rien ne sera rejoué ensuite."
        ));
    } else {
        for event in facts.definition["subscribe"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s["event"].as_str())
            .filter(|event| !event.starts_with("clock."))
        {
            sentences.push(format!("Les événements {event} ne le lanceront plus."));
        }
    }
    sentences
}

/// What retiring does to the runs already admitted: the same cases as the write.
fn run_sentences(
    tx: &Transaction<'_>,
    workflow: &str,
    facts: &Facts,
) -> rusqlite::Result<Vec<String>> {
    let mut out = Vec::new();
    let started = count(tx, workflow, "'running','waiting'")?;
    let queued = count(tx, workflow, "'queued'")?;
    let unfinished = started + queued;
    match &facts.persona {
        _ if facts.state == "invalid" => {
            if unfinished > 0 {
                out.push(format!(
                    "Exécutions non terminées : {unfinished}. Elles seront annulées."
                ));
            }
        }
        Some(persona) if facts.persona_paused => {
            if unfinished > 0 {
                out.push(format!(
                    "Exécutions non terminées : {unfinished}. Elles attendront la reprise du persona {persona}."
                ));
            }
        }
        _ => {
            if started > 0 {
                out.push(format!(
                    "Exécutions déjà commencées : {started}. Elles iront à leur terme."
                ));
            }
            if queued > 0 {
                out.push(format!(
                    "Exécutions en file : {queued}. Elles seront exécutées aussi."
                ));
            }
        }
    }
    let held = count(tx, workflow, "'held'")?;
    if held > 0 {
        let what = if facts.state == "invalid" {
            "Exécutions retenues"
        } else {
            "Exécutions retenues par une pause"
        };
        out.push(format!("{what} : {held}. Elles seront annulées."));
    }
    Ok(out)
}

fn sentences(
    tx: &Transaction<'_>,
    workflow: &str,
    facts: &Facts,
    now_ms: i64,
) -> rusqlite::Result<Vec<String>> {
    let action = offered(facts);
    let mut out = Vec::new();
    match action {
        Action::Retire => {
            out.push("Aucune nouvelle exécution ne démarrera, quel que soit le déclencheur. L’historique, les versions et les réglages sont conservés.".to_owned());
            out.push("Les événements reçus pendant le retrait ne sont pas gardés pour être rejoués, contrairement à une pause.".to_owned());
            out.extend(run_sentences(tx, workflow, facts)?);
            let callers = callers(tx, workflow)?;
            if !callers.is_empty() {
                out.push(format!(
                    "Workflows qui l’appellent : {}. Leur appel sera refusé.",
                    callers.join(", ")
                ));
            }
        }
        Action::Restore => {
            if let Some(version) = facts.active_version {
                out.push(if facts.returns_invalid() {
                    format!("La version {version} reste la version active.")
                } else {
                    format!("La version {version} est remise en service.")
                });
            }
            out.push("Les échéances passées et les événements reçus pendant le retrait ne sont pas rattrapés.".to_owned());
            if facts.returns_invalid() {
                out.push("Il revient invalidé après trois échecs consécutifs : approuvez une nouvelle version pour qu’il redémarre.".to_owned());
            } else {
                if facts.paused {
                    out.push("Il reste en pause : reprenez-le ensuite.".to_owned());
                }
                if let Some(persona) = facts.persona.as_ref().filter(|_| facts.persona_paused) {
                    out.push(format!(
                        "Le persona {persona} est en pause : rien ne démarrera avant sa reprise."
                    ));
                }
            }
        }
    }
    let runners = runners(tx, workflow, now_ms)?;
    let then = match action {
        Action::Retire => Some("Il ne leur sera plus proposé."),
        Action::Restore => (!facts.returns_invalid()).then_some("Il leur sera de nouveau proposé."),
    };
    if let Some(then) = then.filter(|_| !runners.is_empty()) {
        out.push(format!(
            "Personas qui peuvent le lancer : {}. {then}",
            runners.join(", ")
        ));
    }
    out.extend(trigger_sentences(facts, action, now_ms));
    Ok(out)
}

/// Marks what the schedule passed by `now_ms` as skipped, so no occurrence runs late.
fn skip_passed(
    tx: &Transaction<'_>,
    workflow: &str,
    facts: &Facts,
    now_ms: i64,
) -> rusqlite::Result<()> {
    use assistant_core::definitions::validator as definitions;
    let Some(version) = facts.active_version else {
        return Ok(());
    };
    if definitions::clock_instant(&facts.definition).is_some_and(|(_, at)| at <= now_ms) {
        super::webhook::pause::record_clock_skip(tx, workflow, version)?;
    }
    if definitions::cron_schedule(&facts.definition).is_some() {
        super::cron::record_cron_skip(tx, workflow, version, now_ms)?;
    }
    Ok(())
}

impl Store {
    pub(crate) fn workflow_retirement(
        &self,
        workflow: String,
        host: Host,
        now_ms: i64,
    ) -> Result<Option<WorkflowRetirement>, StoreError> {
        self.read(move |tx| {
            let Some(facts) = facts(tx, &workflow)? else {
                return Ok(None);
            };
            let (refusal, reason) = match refusal(tx, &workflow, &facts, offered(&facts), &host)? {
                Some((code, reason)) => (Some(code.to_owned()), reason),
                None => (None, None),
            };
            Ok(Some(WorkflowRetirement {
                refusal,
                reason,
                sentences: sentences(tx, &workflow, &facts, now_ms)?,
                active_version: facts.active_version.and_then(|v| u64::try_from(v).ok()),
                state: facts.state,
            }))
        })
    }

    pub(crate) fn workflow_is_dependency(&self, workflow: String) -> Result<bool, StoreError> {
        self.read(move |tx| {
            let state: Option<String> = tx
                .query_row("SELECT state FROM workflow WHERE id=?1", [&workflow], |r| {
                    r.get(0)
                })
                .optional()?;
            Ok(match state.as_deref() {
                None => false,
                // A held run is never released, so it is not one still to finish.
                Some("disabled") => count(tx, &workflow, "'queued','running','waiting'")? > 0,
                Some(_) => true,
            })
        })
    }

    pub(crate) async fn apply_workflow_retirement(
        &self,
        workflow: String,
        action: Action,
        read: WorkflowRetirementRequest,
        host: Host,
        clock: Arc<dyn Clock>,
    ) -> Result<Outcome, StoreError> {
        self.write(move |tx| {
            let Some(facts) = facts(tx, &workflow)? else {
                return Ok(Outcome::Missing);
            };
            if let Some((code, _)) = refusal(tx, &workflow, &facts, action, &host)? {
                return Ok(Outcome::Refused(code));
            }
            let version = facts.active_version.and_then(|v| u64::try_from(v).ok());
            if read.state != facts.state || read.active_version != version {
                return Ok(Outcome::Refused("workflow_changed"));
            }
            let now =
                crate::run::clock_ms(clock.as_ref()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            let (state, done) = match action {
                Action::Retire => {
                    // An invalidated workflow's runs are frozen: retiring must not release
                    // them. A run held by a persona's pause is never released once retired.
                    if facts.state == "invalid" {
                        cancel_runs(tx, &workflow, "'held','queued','waiting'", now)?;
                        stop_running(tx, &workflow)?;
                    } else {
                        cancel_runs(tx, &workflow, "'held'", now)?;
                    }
                    ("disabled", "retired")
                }
                Action::Restore => {
                    skip_passed(tx, &workflow, &facts, now)?;
                    let state = if facts.failure_streak >= 3 {
                        "invalid"
                    } else {
                        "enabled"
                    };
                    (state, "restored")
                }
            };
            tx.execute(
                "UPDATE workflow SET state=?1 WHERE id=?2",
                params![state, workflow],
            )?;
            super::grants::journal_as(
                tx,
                "workflow",
                &json!({"workflow": workflow, "action": done, "version": version, "at": now}),
            )?;
            Ok(Outcome::Applied(state.into()))
        })
        .await
    }
}
