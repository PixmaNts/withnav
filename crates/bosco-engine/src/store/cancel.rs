//! Ending one run before its last step. A run no worker holds ends at once ([`end_run`], shared
//! with the retirement of a workflow, over [`end_as`], shared with the first start of a restored
//! home); a run being executed is asked to stop and its driver ends
//! it at the next step boundary. A run holding an outside call whose outcome is not recorded is
//! never ended here: it is asked to stop, and the claim or recovery that ends it opens the
//! incident of the unknown outcome.
//!
//! The owner's cancellation is told from any other by the run's `failure_cause`, [`BY_OWNER`],
//! written with the request and kept by whatever ends the run cleanly; `finished_at` says when.
//! The request itself is journalled in `change_log` (`entity_type` `run`).
#![allow(clippy::disallowed_macros)]

use crate::ids::sql_step_task_of;
use std::sync::Arc;

use bosco_core::api::web::{RunCancellation, RunCancelled};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::json;

use super::{Store, StoreError};
use crate::engine::RunCancelOutcome as Outcome;
use crate::ports::clock::Clock;

/// The `failure_cause` of a run its owner cancelled.
const BY_OWNER: &str = "cancelled_by_owner";

/// Withdraws the pending questions of a run ended before its last step.
pub(super) fn withdraw_questions(tx: &Transaction<'_>, run: &str) -> rusqlite::Result<()> {
    let questions: Vec<String> = tx
        .prepare(
            "UPDATE run_question SET state='withdrawn' WHERE run_id=?1 AND state='pending'
             RETURNING id",
        )?
        .query_map([run], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for question in questions {
        super::run_questions::record_withdrawal(tx, &question, "run_cancelled")?;
    }
    Ok(())
}

/// Whether an outside call of the run's current step has no recorded outcome.
fn in_doubt(
    tx: &Transaction<'_>,
    run: &str,
    node: Option<&str>,
    iteration: i64,
) -> rusqlite::Result<bool> {
    if let Some(node) = node
        && super::agent_calls::in_doubt(tx, run, node, iteration)?.is_some()
    {
        return Ok(true);
    }
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM effect WHERE run_id=?1 AND state='dispatching')",
        [run],
        |r| r.get(0),
    )
}

/// Ends as cancelled a run no worker holds: its pending questions are withdrawn and the run a waiting
/// one had called is asked to stop. A run with a call in doubt is only asked to stop.
pub(super) fn end_run(
    tx: &Transaction<'_>,
    run: &str,
    cause: Option<&str>,
    now_ms: i64,
) -> rusqlite::Result<()> {
    let (node, iteration): (Option<String>, i64) = tx.query_row(
        "SELECT next_node, iteration FROM run WHERE id=?1",
        [run],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if in_doubt(tx, run, node.as_deref(), iteration)? {
        return ask_to_stop(tx, run, cause);
    }
    end_as(tx, run, "cancelled", cause, now_ms)?;
    if let Some(node) = node {
        super::calls::cancel_linked_child(tx, run, &node)?;
    }
    Ok(())
}

/// Ends a run in `state` and withdraws its pending questions. No worker holds it and its calls are
/// settled: the caller made sure.
pub(super) fn end_as(
    tx: &Transaction<'_>,
    run: &str,
    state: &str,
    cause: Option<&str>,
    now_ms: i64,
) -> rusqlite::Result<()> {
    tx.execute(
        "UPDATE run SET state=?4, claim_owner=NULL, claim_expiry=NULL,
           wait_reason=NULL, finished_at=?2, failure_cause=COALESCE(?3, failure_cause),
           finished_sequence=(SELECT COALESCE(MAX(finished_sequence),0)+1 FROM run)
         WHERE id=?1",
        params![run, now_ms, cause, state],
    )?;
    withdraw_questions(tx, run)
}

fn ask_to_stop(tx: &Transaction<'_>, run: &str, cause: Option<&str>) -> rusqlite::Result<()> {
    tx.execute(
        "UPDATE run SET cancel_requested=1, failure_cause=COALESCE(?2, failure_cause)
         WHERE id=?1",
        params![run, cause],
    )?;
    Ok(())
}

struct Facts {
    workflow: String,
    state: String,
    node: Option<String>,
    requested: bool,
    /// A worker holds the run: its claim has not expired.
    claimed: bool,
    in_doubt: bool,
}

/// What cancelling does to a run as it is now.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Plan {
    Finished,
    /// Asked to stop before, and still held by a worker or with a call in doubt.
    AlreadyAsked,
    /// No worker holds it: it ends at once.
    End,
    /// Asked to stop, then ended by the worker that holds it or by the next one that claims it.
    Ask,
}

impl Facts {
    fn plan(&self) -> Plan {
        // A word that names no state is left as a finished run is.
        let open = super::run_state(&self.state).is_some_and(|state| !state.is_finished());
        if !open {
            Plan::Finished
        } else if !(self.claimed || self.in_doubt) {
            // A request does not end a run that nobody executes: one asked to stop by an older
            // release could still park on a question, until its answer.
            Plan::End
        } else if self.requested {
            Plan::AlreadyAsked
        } else {
            Plan::Ask
        }
    }
}

fn facts(tx: &Transaction<'_>, run: &str, now_ms: i64) -> rusqlite::Result<Option<Facts>> {
    let row = tx
        .query_row(
            "SELECT workflow_id, state, next_node, iteration, cancel_requested<>0,
                state='running' AND COALESCE(claim_expiry>?2, 0)
             FROM run WHERE id=?1",
            params![run, now_ms],
            |r| {
                Ok((
                    Facts {
                        workflow: r.get(0)?,
                        state: r.get(1)?,
                        node: r.get(2)?,
                        requested: r.get(4)?,
                        claimed: r.get(5)?,
                        in_doubt: false,
                    },
                    r.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((mut facts, iteration)) = row else {
        return Ok(None);
    };
    facts.in_doubt = in_doubt(tx, run, facts.node.as_deref(), iteration)?;
    Ok(Some(facts))
}

/// The unfinished run (id, workflow) that `run` called and waits for.
fn called(
    tx: &Transaction<'_>,
    run: &str,
    facts: &Facts,
) -> rusqlite::Result<Option<(String, String)>> {
    tx.query_row(
        "SELECT c.id, c.workflow_id FROM nested_call n JOIN run c ON c.id=n.child_run_id
         WHERE n.parent_run_id=?1 AND n.step_id=?2 AND c.state IN ('queued','running','waiting')",
        params![run, facts.node],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

/// The unfinished run (id, workflow) that called `run` and is not itself being stopped.
fn caller(tx: &Transaction<'_>, run: &str) -> rusqlite::Result<Option<(String, String)>> {
    tx.query_row(
        "SELECT p.id, p.workflow_id FROM nested_call n JOIN run p ON p.id=n.parent_run_id
         WHERE n.child_run_id=?1 AND p.cancel_requested=0
           AND p.state IN ('queued','running','waiting')",
        [run],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

const STEP_FIRST: &str = "L’arrêt est demandé : l’étape en cours se termine d’abord.";

fn sentences(tx: &Transaction<'_>, run: &str, facts: &Facts) -> rusqlite::Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    match facts.plan() {
        Plan::Finished => return Ok(out),
        Plan::AlreadyAsked => return Ok(vec![STEP_FIRST.into()]),
        Plan::End => {
            out.push("L’exécution s’arrête tout de suite. Aucune autre étape ne sera faite.".into())
        }
        Plan::Ask if facts.claimed => {
            out.push("L’étape en cours se termine d’abord, puis l’exécution s’arrête.".into());
            out.push("Un appel déjà lancé (outil, persona, modèle) n’est pas coupé : il va jusqu’à sa réponse ou son délai.".into());
        }
        Plan::Ask => out.push(
            "L’exécution s’arrêtera dès qu’elle sera reprise. Aucune autre étape ne sera faite."
                .into(),
        ),
    }
    out.push("Ce qu’un outil externe a déjà fait n’est pas annulé.".into());
    if facts.in_doubt {
        out.push("Un appel externe n’a pas encore de résultat enregistré. S’il pouvait agir et reste inconnu, un incident est ouvert et l’exécution n’est pas présentée comme annulée.".into());
    }
    let count = |sql: &str| tx.query_row(sql, [run], |r| r.get::<_, i64>(0));
    let questions = count("SELECT count(*) FROM run_question WHERE run_id=?1 AND state='pending'")?;
    if questions > 0 {
        out.push(format!(
            "Questions en attente : {questions}. Elles seront retirées."
        ));
    }
    if let Some((child, workflow)) = called(tx, run, facts)? {
        out.push(format!(
            "Elle attend l’exécution {child} du workflow {workflow}, qui sera arrêtée aussi."
        ));
    }
    if let Some((parent, workflow)) = caller(tx, run)? {
        out.push(format!(
            "Elle a été appelée par l’exécution {parent} du workflow {workflow}, dont l’étape d’appel échouera. Cet échec-là compte pour {workflow}."
        ));
    }
    let tasks = count(concat!(
        "SELECT count(*) FROM task WHERE ",
        sql_step_task_of!("id", "?1")
    ))?;
    if tasks > 0 {
        out.push(format!(
            "Tâches créées par cette exécution : {tasks}. Elles restent telles quelles."
        ));
    }
    out.push("L’annulation ne compte pas comme un échec du workflow.".into());
    Ok(out)
}

impl Store {
    pub(crate) fn run_cancellation(
        &self,
        run: String,
        now_ms: i64,
    ) -> Result<Option<RunCancellation>, StoreError> {
        self.read(move |tx| {
            let Some(facts) = facts(tx, &run, now_ms)? else {
                return Ok(None);
            };
            Ok(Some(RunCancellation {
                sentences: sentences(tx, &run, &facts)?,
                refusal: (facts.plan() == Plan::Finished).then(|| "run_finished".to_owned()),
                cancel_requested: facts.plan() == Plan::AlreadyAsked,
                state: facts.state,
            }))
        })
    }

    pub(crate) async fn cancel_run(
        &self,
        run: String,
        clock: Arc<dyn Clock>,
    ) -> Result<Outcome, StoreError> {
        let outcome = self
            .write(move |tx| {
                let now = crate::run::clock_ms(clock.as_ref())
                    .map_err(|_| rusqlite::Error::InvalidQuery)?;
                let Some(facts) = facts(tx, &run, now)? else {
                    return Ok(Outcome::Missing);
                };
                let (state, action) = match facts.plan() {
                    Plan::Finished => return Ok(Outcome::Finished),
                    Plan::AlreadyAsked => (facts.state, None),
                    Plan::End => {
                        end_run(tx, &run, Some(BY_OWNER), now)?;
                        ("cancelled".to_owned(), Some("cancelled"))
                    }
                    Plan::Ask => {
                        ask_to_stop(tx, &run, Some(BY_OWNER))?;
                        (facts.state, Some("cancel_requested"))
                    }
                };
                if let Some(action) = action {
                    super::grants::journal_as(
                        tx,
                        "run",
                        &json!({"run": run, "workflow": facts.workflow, "action": action, "at": now}),
                    )?;
                }
                Ok(Outcome::Accepted(RunCancelled {
                    cancel_requested: state != "cancelled",
                    state,
                }))
            })
            .await?;
        // The run that called it, the one it called, and a run left without a worker are the
        // event-run worker's to wake.
        if matches!(outcome, Outcome::Accepted(_)) {
            self.schedule_changed.notify_one();
        }
        Ok(outcome)
    }
}
