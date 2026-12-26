//! What the first start of a restored home does before anything else runs: whatever the source
//! home may have done after the backup is not done a second time. The unfinished runs end
//! `stopped`, the schedules, missions and HTTP sources skip what came due meanwhile, the tasks an
//! automatic persona would start wait for the owner, and one incident tells him. All of it is one
//! transaction: a start cut off has written nothing, and the incident, whose id comes from the
//! restore, tells a second pass that the first one committed.
//!
//! It is only for a home nobody has used since the restore. An older release does not know about
//! any of this: when it served the home first, its workers went on with everything, and stopping
//! runs weeks later would cut work the owner relies on. [`position`] tells the two apart.
#![allow(clippy::disallowed_macros)]

use std::path::Path;
use std::sync::Arc;

use assistant_core::execution::EffectClass;
use rusqlite::{Connection, OpenFlags, Transaction, params};

use super::effects::class_named;
use super::{Store, StoreError};
use crate::engine::{RestoreSettled, RestoredHome};
use crate::ports::clock::Clock;

/// The `failure_cause` of a run stopped because its home was restored.
const CAUSE: &str = "home_restored";
/// The category of the summary incident.
const CATEGORY: &str = "home_restored";
/// How many runs, schedules, missions or tasks the summary names before counting the rest.
const NAMED: usize = 10;
const NAME_CHARS: usize = 120;
const BLOCKED: &str = "Bosco a été restauré depuis une sauvegarde : ce persona a peut-être déjà fait cette tâche. Remettez-la à faire pour qu’il la prenne.";

/// What was used of an engine database, as counters every worker or owner's action moves: compared
/// between the backup and the first start. It leaves out what a start or an offline command writes
/// before any worker (the owner's zone, a provisioned webhook), and a table an older schema lacks
/// counts as empty, since a migration creates it so. The text is stored in the home's mark, which
/// another release may compare: a changed formula would read an unused home as a used one, and its
/// runs would go on. Never change it.
pub(super) fn position(connection: &Connection) -> rusqlite::Result<String> {
    const TABLES: [(&str, &str); 12] = [
        ("event", "max(admission_id)"),
        ("run", "count(*)+sum(claim_generation)"),
        (
            "run",
            concat!("sum(state IN (", sql_unfinished_run_states!(), "))"),
        ),
        ("effect", "count(*)"),
        ("card", "count(*)+sum(state<>'pending')"),
        ("task", "count(*)+sum(revision)"),
        ("change_log", "max(sequence)"),
        ("mission", "count(*)+sum(coalesce(next_due,0))"),
        ("timer", "count(*)+sum(coalesce(next_due,0))"),
        (
            "source",
            "sum(coalesce(last_success,0)+coalesce(unixepoch(cursor),0))",
        ),
        (
            "kv_entry",
            "sum(CASE WHEN owner_kind='cron.skip' THEN CAST(value AS INTEGER) ELSE 0 END)",
        ),
        ("retention_pass", "max(finished_at)"),
    ];
    let mut out = "1".to_owned();
    for (table, counter) in TABLES {
        let exists: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [table],
            |r| r.get(0),
        )?;
        let value: i64 = if exists {
            connection.query_row(
                &format!("SELECT coalesce({counter},0) FROM {table}"),
                [],
                |r| r.get(0),
            )?
        } else {
            0
        };
        out.push_str(&format!(":{value}"));
    }
    Ok(out)
}

/// [`position`] of the database file at `path`, as an unused one when there is none.
pub(crate) fn position_of(path: &Path) -> Result<String, StoreError> {
    let connection = if path.is_file() {
        Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?
    } else {
        Connection::open_in_memory()?
    };
    Ok(position(&connection)?)
}

/// Records what a run's calls without an outcome came to. One that may have acted keeps the
/// incident a crash would have opened; a read is simply over.
fn settle_calls(tx: &Transaction<'_>, run: &str, coordinator: &str) -> rusqlite::Result<()> {
    const REASON: &str = "the home was restored while the outcome of this call was unknown";
    let effects: Vec<(String, String)> = tx
        .prepare(
            "SELECT id, effect_class FROM effect WHERE run_id=?1 AND state='dispatching' ORDER BY id",
        )?
        .query_map([run], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (effect, class) in effects {
        if class_named(&class) == Some(EffectClass::Read) {
            tx.execute(
                "UPDATE effect SET state='failed', outcome=?2 WHERE id=?1",
                params![effect, REASON],
            )?;
        } else {
            super::effects::mark_unknown(tx, run, &effect, coordinator, REASON)?;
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
        super::effects::insert_unknown_incident(tx, run, &call, coordinator, REASON)?;
    }
    Ok(())
}

/// Stops every unfinished run; their workflow and id, in admission order. The failure streak of
/// their workflows is left alone.
fn stop_runs(tx: &Transaction<'_>, coordinator: &str, now: i64) -> rusqlite::Result<Vec<String>> {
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
        settle_calls(tx, &run, coordinator)?;
        super::cancel::end_as(tx, &run, "stopped", Some(CAUSE), now)?;
        stopped.push(format!("{workflow} ({run})"));
    }
    Ok(stopped)
}

/// Marks every occurrence passed by `now` as skipped, whatever the workflow's catch-up policy;
/// the workflows in service that missed one.
fn skip_schedules(tx: &Transaction<'_>, now: i64) -> rusqlite::Result<Vec<String>> {
    let mut missed = Vec::new();
    for pending in super::cron::pending_cron_in(tx, None)? {
        if super::cron::due_cron(&pending, None, now).is_some_and(|due| due.due.missed > 0) {
            missed.push(pending.workflow.clone());
        }
        super::cron::record_cron_skip(tx, &pending.workflow, pending.version, now)?;
    }
    for pending in super::clock::pending_clock_in(tx, None)? {
        if assistant_core::input::instant_ms(&pending.at).is_some_and(|at| at <= now) {
            super::webhook::pause::record_clock_skip(tx, &pending.workflow, pending.version)?;
            missed.push(pending.workflow);
        }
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

/// Moves the recurring missions past `now` and stops the one-time ones already due; their titles.
fn skip_missions(tx: &Transaction<'_>, now: i64) -> rusqlite::Result<Vec<String>> {
    let titles = tx
        .prepare(
            "SELECT title FROM mission WHERE state='active' AND next_due<=?1 ORDER BY next_due, id",
        )?
        .query_map([now], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    tx.execute(
        &format!(
            "UPDATE mission SET next_due={}
             WHERE state='active' AND next_due<=?1 AND interval_ms IS NOT NULL",
            super::persona::NEXT_DUE_AFTER
        ),
        [now],
    )?;
    tx.execute(
        "UPDATE mission SET state='stopped', next_due=NULL WHERE state='active' AND next_due<=?1",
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
        coordinator: &'static str,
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
            let in_use = format!("home-restored-in-use:{}", home.id);
            if written(&in_use)? {
                return Ok(RestoreSettled::InUse);
            }
            if position(tx)? != home.position {
                let text = "Bosco a été restauré depuis une sauvegarde, et il a déjà servi depuis, avec une version plus ancienne qui n’arrête rien au premier démarrage. Cette version n’a donc rien arrêté, rien sauté et rien bloqué.\n\nCe qui était en cours dans la sauvegarde a pu continuer dès ce premier démarrage, et refaire ce que le Bosco d’origine avait déjà fait. Vérifiez-le si le Bosco d’origine a fonctionné après la sauvegarde.";
                super::kanban::insert_owner_incident(
                    tx,
                    &in_use,
                    CATEGORY,
                    "Bosco restauré : rien n’a été arrêté",
                    text,
                )?;
                return Ok(RestoreSettled::InUse);
            }
            let now =
                crate::run::clock_ms(clock.as_ref()).map_err(|_| rusqlite::Error::InvalidQuery)?;
            // Everything below is skipped up to `now`: earlier than the backup, it would skip
            // nothing and the clock, once right, would catch all of it up.
            if now < home.backup_ms {
                return Ok(RestoreSettled::ClockBehind { now_ms: now });
            }
            // A backup brings back what he may have withdrawn since: buttons ask again.
            super::extension_actions::forget_waivers(tx, None)?;
            let runs = stop_runs(tx, coordinator, now)?;
            let schedules = skip_schedules(tx, now)?;
            let sources = super::source::skip_missed(tx, now)?;
            let missions = skip_missions(tx, now)?;
            // The source home may have sent them since the backup.
            tx.execute(
                "UPDATE extension_message SET telegram='restored' WHERE telegram='waiting'",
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
            paragraph(&mut text, "Missions échues non lancées", &missions);
            paragraph(&mut text, "Tâches automatiques bloquées en attendant votre accord", &tasks);
            if running > 0 {
                text.push_str(&format!("\n\nTâches en cours d’un persona, mises en échec sans être reprises : {running}."));
            }
            text.push_str("\n\nPour refaire ce qui compte encore, vérifiez d’abord que le Bosco d’origine ne l’a pas fait. Une exécution ne se reprend pas : son workflow tournera à son prochain événement ou à son prochain horaire. Ce qui est urgent est à faire à la main. Une tâche bloquée se remet à faire depuis sa fiche. Une mission d’une seule fois se recrée. Les prochains horaires partent normalement.");
            text.push_str("\n\nCe qui est arrivé après la sauvegarde (messages, articles d’une source) est inconnu de celui-ci : un workflow qui le relit le traitera comme nouveau.");
            super::kanban::insert_owner_incident(tx, &incident, CATEGORY, &title(runs.len()), &text)?;
            Ok(RestoreSettled::Stopped(runs.len()))
        })
        .await
    }
}
