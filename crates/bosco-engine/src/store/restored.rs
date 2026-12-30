//! What the first start of a restored home does before anything else runs: whatever the source
//! home may have done after the backup is not done a second time. The unfinished runs end
//! `stopped`, the schedules, scheduled tasks and HTTP sources skip what came due meanwhile, the tasks an
//! automatic persona would start wait for the owner, and one incident tells him. All of it is one
//! transaction: a start cut off has written nothing, and the incident, whose id comes from the
//! restore, tells a second pass that the first one committed.
#![allow(clippy::disallowed_macros)]

use super::kanban::Incident;
use std::sync::Arc;

use bosco_core::execution::EffectClass;
use rusqlite::{Transaction, params};

use super::effects::class_name;
use super::{Store, StoreError};
use crate::engine::{RestoreSettled, RestoredHome};
use crate::ports::clock::Clock;

/// The `failure_cause` of a run stopped because its home was restored.
const CAUSE: &str = "home_restored";
/// The category of the summary incident.
const CATEGORY: &str = "home_restored";
/// How many runs, schedules, scheduled tasks or tasks the summary names before counting the rest.
const NAMED: usize = 10;
const NAME_CHARS: usize = 120;
const BLOCKED: &str = "Bosco a été restauré depuis une sauvegarde : ce persona a peut-être déjà fait cette tâche. Remettez-la à faire pour qu’il la prenne.";

/// Records what a run's calls without an outcome came to. One that may have acted keeps the
/// incident a crash would have opened; a read is simply over.
fn settle_calls(tx: &Transaction<'_>, run: &str, bosco: &str) -> rusqlite::Result<()> {
    const REASON: &str = "the home was restored while the outcome of this call was unknown";
    let effects: Vec<(String, String)> = tx
        .prepare(
            "SELECT id, effect_class FROM effect WHERE run_id=?1 AND state='dispatching' ORDER BY id",
        )?
        .query_map([run], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (effect, class) in effects {
        if class == class_name(EffectClass::Read) {
            tx.execute(
                "UPDATE effect SET state='failed', outcome=?2 WHERE id=?1",
                params![effect, REASON],
            )?;
        } else {
            super::effects::mark_unknown(tx, run, &effect, bosco, REASON)?;
        }
    }
    let (node, iteration): (Option<String>, i64) = tx.query_row(
        "SELECT next_node, iteration FROM run WHERE id=?1",
        [run],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if let Some(node) = node
        && let Some(seq) = super::agent_calls::in_doubt(tx, run, &node, iteration)?
    {
        let call = crate::ids::agent_call(run, &node, seq);
        super::effects::insert_unknown_incident(tx, run, &call, bosco, REASON)?;
    }
    Ok(())
}

/// Stops every unfinished run; their workflow and id, in admission order. The failure streak of
/// their workflows is left alone.
fn stop_runs(tx: &Transaction<'_>, bosco: &str, now: i64) -> rusqlite::Result<Vec<String>> {
    let runs: Vec<(String, String)> = tx
        .prepare(concat!(
            "SELECT id, workflow_id FROM run WHERE state IN (",
            sql_unfinished_run_states!(),
            ")
             ORDER BY admission_sequence, id"
        ))?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut stopped = Vec::with_capacity(runs.len());
    for (run, workflow) in runs {
        settle_calls(tx, &run, bosco)?;
        super::cancel::end_as(tx, &run, "stopped", Some(CAUSE), now)?;
        stopped.push(format!("{workflow} ({run})"));
    }
    Ok(stopped)
}

/// Marks every occurrence passed by `now` as skipped, whatever the workflow's catch-up policy;
/// the workflows in service that missed one.
fn skip_schedules(tx: &Transaction<'_>, now: i64) -> rusqlite::Result<Vec<String>> {
    let mut missed = Vec::new();
    for pending in super::clock::pending_clock_in(tx, None)? {
        if pending.due(now).missed > 0 {
            missed.push(pending.workflow.clone());
        }
        super::clock::record_clock_skip(tx, &pending.workflow, pending.version, now)?;
    }
    let mut in_service =
        tx.prepare("SELECT EXISTS(SELECT 1 FROM workflow WHERE id=?1 AND state='enabled')")?;
    let mut named = Vec::new();
    for workflow in missed {
        if in_service.query_row([&workflow], |r| r.get(0))? {
            named.push(workflow);
        }
    }
    Ok(named)
}

/// Moves the recurring scheduled tasks past `now` and stops the one-time ones already due; their titles.
fn skip_scheduled_tasks(tx: &Transaction<'_>, now: i64) -> rusqlite::Result<Vec<String>> {
    let titles = tx
        .prepare(
            "SELECT title FROM scheduled_task WHERE state='active' AND next_due<=?1 ORDER BY next_due, id",
        )?
        .query_map([now], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    tx.execute(
        &format!(
            "UPDATE scheduled_task SET next_due={}
             WHERE state='active' AND next_due<=?1 AND interval_ms IS NOT NULL",
            super::persona::NEXT_DUE_AFTER
        ),
        [now],
    )?;
    tx.execute(
        "UPDATE scheduled_task SET state='stopped', next_due=NULL WHERE state='active' AND next_due<=?1",
        [now],
    )?;
    Ok(titles)
}

/// One paragraph naming the first of `items`, nothing when there is none.
fn paragraph(out: &mut String, heading: &str, items: &[String]) {
    if items.is_empty() {
        return;
    }
    out.push_str(&format!("\n\n{heading} : {}.", items.len()));
    for item in items.iter().take(NAMED) {
        out.push_str(&format!(
            "\n- {}",
            item.chars().take(NAME_CHARS).collect::<String>()
        ));
    }
    if items.len() > NAMED {
        out.push_str(&format!("\n… et {} autres.", items.len() - NAMED));
    }
}

fn title(runs: usize) -> String {
    match runs {
        0 => "Bosco restauré : aucune exécution à arrêter, rien n’a été renvoyé".to_owned(),
        1 => "Bosco restauré : 1 exécution arrêtée, rien n’a été renvoyé".to_owned(),
        _ => format!("Bosco restauré : {runs} exécutions arrêtées, rien n’a été renvoyé"),
    }
}

impl Store {
    /// Settles the restored home `home` ([`super::restored`]).
    pub(crate) async fn settle_restored(
        &self,
        home: RestoredHome,
        auto_personas: Vec<String>,
        bosco: &'static str,
        clock: Arc<dyn Clock>,
    ) -> Result<RestoreSettled, StoreError> {
        self.write(move |tx| {
            let written = |id: &str| {
                tx.query_row("SELECT EXISTS(SELECT 1 FROM task WHERE id=?1)", [id], |r| {
                    r.get::<_, bool>(0)
                })
            };
            let incident = format!("home-restored:{}", home.id);
            if written(&incident)? {
                return Ok(RestoreSettled::Already);
            }
            let now =
                crate::run::clock_ms(clock.as_ref()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            // Everything below is skipped up to `now`: earlier than the backup, it would skip
            // nothing and the clock, once right, would catch all of it up.
            if now < home.backup_ms {
                return Ok(RestoreSettled::ClockBehind { now_ms: now });
            }
            // A backup brings back what he may have withdrawn or answered since: buttons ask again.
            super::app_actions::forget_consents(tx, None)?;
            let runs = stop_runs(tx, bosco, now)?;
            let schedules = skip_schedules(tx, now)?;
            let sources = super::source::skip_missed(tx, now)?;
            let scheduled_tasks = skip_scheduled_tasks(tx, now)?;
            // The source home may have sent them since the backup.
            tx.execute(
                "UPDATE app_message SET telegram='restored' WHERE telegram='waiting'",
                [],
            )?;
            let tasks = super::kanban::block_auto_tasks(tx, &auto_personas, BLOCKED)?;
            let running: i64 = tx.query_row(
                "SELECT count(*) FROM task WHERE state='running' AND kind='task'",
                [],
                |r| r.get(0),
            )?;
            let mut text = "Bosco repart d’une sauvegarde. Rien n’a été renvoyé : ce qui était en cours est arrêté, car le Bosco d’origine a pu le terminer après la sauvegarde.".to_owned();
            paragraph(&mut text, "Exécutions arrêtées", &runs);
            paragraph(&mut text, "Workflows dont un horaire est passé sans être rattrapé", &schedules);
            paragraph(&mut text, "Sources HTTP dont un relevé est passé sans être rattrapé", &sources);
            paragraph(&mut text, "Tâches programmées échues non lancées", &scheduled_tasks);
            paragraph(&mut text, "Tâches automatiques bloquées en attendant votre accord", &tasks);
            if running > 0 {
                text.push_str(&format!("\n\nTâches en cours d’un persona, mises en échec sans être reprises : {running}."));
            }
            text.push_str("\n\nPour refaire ce qui compte encore, vérifiez d’abord que le Bosco d’origine ne l’a pas fait. Une exécution ne se reprend pas : son workflow tournera à son prochain événement ou à son prochain horaire. Ce qui est urgent est à faire à la main. Une tâche bloquée se remet à faire depuis sa fiche. Une tâche programmée d’une seule fois se recrée. Les prochains horaires partent normalement.");
            text.push_str("\n\nCe qui est arrivé après la sauvegarde (messages, articles d’une source) est inconnu de celui-ci : un workflow qui le relit le traitera comme nouveau.");
            super::kanban::insert_incident(tx, Incident {
                id: &incident,
                // The creator the schema keeps for what the engine opens on its own; the
                // category says what it is about.
                creator: "effect_recovery",
                persona: None,
                category: CATEGORY,
                title: &title(runs.len()),
                description: &text,
                evidence: &[],
                interrupted: None,
            })?;
            Ok(RestoreSettled::Stopped(runs.len()))
        })
        .await
    }
}
