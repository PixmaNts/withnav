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
}

fn facts(tx: &Transaction<'_>, workflow: &str) -> rusqlite::Result<Option<Facts>> {
    let row = tx
        .query_row(
            "SELECT w.state, w.active_version, w.persona_id, w.failure_streak, v.definition
             FROM workflow w LEFT JOIN definition_version v ON v.target_kind='workflow'
               AND v.target_id=w.id AND v.version=w.active_version
             WHERE w.id=?1",
            [workflow],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((state, active_version, persona, failure_streak, definition)) = row else {
        return Ok(None);
    };
    Ok(Some(Facts {
        state,
        active_version,
        persona,
        failure_streak,
        definition: definition
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or(Value::Null),
        paused: super::webhook::pause::paused(tx, workflow)?,
    }))
}

fn count(tx: &Transaction<'_>, workflow: &str, states: &str) -> rusqlite::Result<i64> {
    tx.query_row(
        &format!("SELECT count(*) FROM run WHERE workflow_id=?1 AND state IN ({states})"),
        [workflow],
        |r| r.get(0),
    )
}

/// The action the workflow's state offers.
fn offered(facts: &Facts) -> Action {
    if facts.state == "disabled" {
        Action::Restore
    } else {
        Action::Retire
    }
}

/// Why `action` is refused on the workflow as it is now.
fn refusal(
    tx: &Transaction<'_>,
    workflow: &str,
    facts: &Facts,
    action: Action,
    personas: &[String],
) -> rusqlite::Result<Option<&'static str>> {
    Ok(match action {
        Action::Retire if facts.state == "disabled" => Some("already_retired"),
        // The pause would keep the waiting runs from ever starting, and a retired workflow
        // cannot be resumed.
        Action::Retire if facts.paused && count(tx, workflow, "'queued','waiting'")? > 0 => {
            Some("paused_with_waiting_runs")
        }
        Action::Retire => None,
        Action::Restore if facts.state != "disabled" => Some("not_retired"),
        Action::Restore => match &facts.persona {
            Some(persona) => {
                let recorded: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM persona WHERE id=?1)",
                    [persona],
                    |r| r.get(0),
                )?;
                (!recorded || !personas.contains(persona)).then_some("persona_missing")
            }
            None => None,
        },
    })
}

/// The workflows still in service whose active version calls `callee`, as a step or as an
/// agent's tool.
fn callers(tx: &Transaction<'_>, callee: &str) -> rusqlite::Result<Vec<String>> {
    let tool = format!("workflow:{callee}");
    let rows = tx
        .prepare(
            "SELECT w.id, v.definition FROM workflow w
             JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id
               AND v.version=w.active_version
             WHERE w.id<>?1 AND w.state<>'disabled' ORDER BY w.id",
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
    if let Some((at, at_ms)) = definitions::clock_instant(&facts.definition) {
        sentences.push(match action {
            Action::Retire => format!("Son instant prévu, {at}, ne le lancera pas."),
            Action::Restore if at_ms <= now_ms => {
                format!("Son instant prévu, {at}, est passé : il ne partira pas.")
            }
            Action::Restore => format!("Il partira à son instant prévu, {at}."),
        });
    }
    if let Some(schedule) = definitions::cron_schedule(&facts.definition) {
        let schedule = crate::cron::sentence(&schedule);
        sentences.push(match action {
            Action::Retire => format!("Sa planification ({schedule}) ne le lancera plus."),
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
            "Sa source webhook reste en place : pendant le retrait, l’émetteur reçoit le même refus que pour une source arrêtée."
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
            let started = count(tx, workflow, "'running','waiting'")?;
            if started > 0 {
                out.push(format!(
                    "Exécutions déjà commencées : {started}. Elles iront à leur terme."
                ));
            }
            let queued = count(tx, workflow, "'queued'")?;
            if queued > 0 {
                out.push(format!(
                    "Exécutions en file : {queued}. Elles seront exécutées aussi."
                ));
            }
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
                out.push(format!("La version {version} est remise en service."));
            }
            out.push("Les échéances passées et les événements reçus pendant le retrait ne sont pas rattrapés.".to_owned());
            if facts.paused {
                out.push("Il reste en pause : reprenez-le ensuite.".to_owned());
            }
            if facts.failure_streak >= 3 {
                out.push("Il revient invalidé après trois échecs consécutifs : approuvez une nouvelle version pour qu’il redémarre.".to_owned());
            }
        }
    }
    let runners = runners(tx, workflow, now_ms)?;
    if !runners.is_empty() {
        let then = match action {
            Action::Retire => "Il ne leur sera plus proposé.",
            Action::Restore => "Il leur sera de nouveau proposé.",
        };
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
        personas: Vec<String>,
        now_ms: i64,
    ) -> Result<Option<WorkflowRetirement>, StoreError> {
        self.read(move |tx| {
            let Some(facts) = facts(tx, &workflow)? else {
                return Ok(None);
            };
            Ok(Some(WorkflowRetirement {
                refusal: refusal(tx, &workflow, &facts, offered(&facts), &personas)?
                    .map(str::to_owned),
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
        personas: Vec<String>,
        clock: Arc<dyn Clock>,
    ) -> Result<Outcome, StoreError> {
        self.write(move |tx| {
            let Some(facts) = facts(tx, &workflow)? else {
                return Ok(Outcome::Missing);
            };
            if let Some(code) = refusal(tx, &workflow, &facts, action, &personas)? {
                return Ok(Outcome::Refused(code));
            }
            let version = facts.active_version.and_then(|v| u64::try_from(v).ok());
            if read.state != facts.state || read.active_version != version {
                return Ok(Outcome::Refused("workflow_changed"));
            }
            let now =
                crate::run::clock_ms(clock.as_ref()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            let (state, done) = match action {
                Action::Retire => ("disabled", "retired"),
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
