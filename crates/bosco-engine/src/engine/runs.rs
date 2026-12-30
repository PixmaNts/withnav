//! Running workflows: drain the queued runs, admit one owner's note for one named workflow and
//! run it, and resume the runs that waited. And the runs as the web API reads them.

use bosco_core::api::web::{Page, PathStep, RunDetail, RunItem, RunQuery};
use bosco_core::time::instant;

use super::query::{cursor, diagnostic, limit};
use super::{Engine, EngineError};
use crate::history::projection;
use crate::refusal::Refusal;
use crate::store::notes::NoteAdmission;
use crate::store::workflow_views::RunFilter;
use crate::store::{RUN_STATES, run_state};
use crate::workers::drive;

/// The most nodes a run detail lists; a longer path is marked truncated.
const PATH_LIMIT: usize = 200;

/// How long a running run's expired claim must stay untaken before it is reported as stalled.
const STALLED_CLAIM_MS: i64 = 5 * 60 * 1000;

impl Engine {
    /// Runs, newest first, filtered by equality on workflow and state.
    pub fn runs(&self, query: &RunQuery) -> Result<Page<RunItem>, EngineError> {
        let mut errors = Vec::new();
        if query.workflow.as_deref() == Some("") {
            errors.push(diagnostic("workflow", "empty workflow id"));
        }
        if let Some(state) = &query.state
            && !RUN_STATES.iter().any(|(name, _)| name == state)
        {
            errors.push(diagnostic("state", "unknown run state"));
        }
        let after = cursor(query.cursor.as_deref(), &mut errors);
        let limit = limit(query.limit, &mut errors);
        if !errors.is_empty() {
            return Err(EngineError::Invalid(errors));
        }
        Ok(self.store.run_page(RunFilter {
            workflow: query.workflow.clone(),
            state: query.state.clone(),
            after,
            limit,
            stalled_before: self.now_ms() - STALLED_CLAIM_MS,
        })?)
    }

    /// One run: its path and numeric usage in commit order, its outputs and its effects.
    pub fn run(&self, id: &str) -> Result<Option<RunDetail>, EngineError> {
        // One node past the bound, so the projection can say the path was cut.
        let Some(record) = self.store.run_detail(
            id.to_owned(),
            PATH_LIMIT + 1,
            self.now_ms() - STALLED_CLAIM_MS,
        )?
        else {
            return Ok(None);
        };
        let state = run_state(&record.item.state)
            .ok_or_else(|| EngineError::Store("a run has an unknown state".into()))?;
        let history = projection::project(state, record.nodes, PATH_LIMIT);
        let right_withdrawn = self.store.run_withdrawn_right(id.to_owned())?;
        Ok(Some(RunDetail {
            right_withdrawn,
            item: record.item,
            path: history
                .nodes
                .into_iter()
                .map(|node| PathStep {
                    node_id: node.node_id,
                    iteration: node.iteration,
                    duration_ms: node.duration_ms,
                    usage: node.usage,
                    decision: node.decision,
                    failure: node.failure,
                    nothing_found: node.nothing_found,
                    unanswered: node.unanswered,
                })
                .collect(),
            truncated: history.truncated,
            outputs: record.outputs,
            effects: record.effects,
        }))
    }

    /// Requeue the expired claims of the runs `sources` started, then run every queued one to its
    /// end; returns how many runs finished. Wakes the callers waiting on them.
    async fn drive(
        &self,
        sources: &[&str],
        before_finish: Option<&drive::BeforeFinish>,
        before_step: Option<&drive::BeforeStep>,
    ) -> Result<u64, EngineError> {
        let (clock, ports) = (self.clock.clone(), self.ports());
        let finished = drive::drain(
            &self.store,
            clock,
            ports,
            sources,
            before_finish,
            before_step,
        )
        .await;
        self.call_settled.notify_waiters();
        finished
    }

    /// Runs what every source of Bosco's own started: called at `bosco serve` start.
    pub async fn drain_runs(&self) -> Result<u64, EngineError> {
        self.drive(&drive::SOURCES, None, None).await
    }

    /// Runs what `source` alone started.
    pub async fn drive_source_runs(&self, source: &str) -> Result<u64, EngineError> {
        self.drive(&[source], None, None).await
    }

    /// [`Engine::drain_runs`] for a host that has just started. The database is locked to this
    /// process, so a run claimed when it was opened was left by a stopped one: its claim is taken
    /// back at once, and it is recovered (mid-step, or with an MCP call recorded as dispatching)
    /// without waiting for the next note. The runs of the HTTP sources, stopped ones included, are
    /// recovered the same way. Returns how many runs finished.
    pub async fn drain_at_startup(&self) -> Result<u64, EngineError> {
        let left = std::mem::take(&mut *self.left.lock().unwrap_or_else(|e| e.into_inner()));
        self.store.expire_claims(left, self.clock_now_ms()?).await?;
        Ok(self.drain_runs().await? + self.drive_resumable_runs().await?)
    }

    /// Drives every run that may go on, whatever started it, for as long as the host serves: one
    /// just admitted, one whose question is answered or expired, whose instant came, or whose
    /// called workflow ended, and one a stopped worker left claimed.
    ///
    /// Each drive is a task of its own, so a slow step delays no other source and no answer; they
    /// end with this future. Several may look at one source: a run is claimed by one of them.
    pub(crate) async fn run_event_runs(self) {
        let mut drives = tokio::task::JoinSet::new();
        loop {
            // Taken before the drives start: what is committed since is driven next.
            let changed = self.store.runs_changed.notified();
            while drives.try_join_next().is_some() {}
            match self.wake_resumable().await {
                Ok(sources) => {
                    for source in sources {
                        let engine = self.clone();
                        drives.spawn(async move { engine.resume_source(&source).await });
                    }
                }
                Err(error) => tracing::error!(%error, "looking for runs to resume failed"),
            }
            let next = self.store.next_schedule().ok().flatten();
            self.sleep_until_due(next, changed).await;
        }
    }

    /// Requeues what an expired question, a due instant or an ended call lets go on; the sources
    /// with a run to go on with.
    async fn wake_resumable(&self) -> Result<Vec<String>, EngineError> {
        let now = self.clock_now_ms()?;
        // One overdue question that cannot be closed must not hold the runs that can go on.
        if let Err(error) = self.store.expire_step_questions(now).await {
            tracing::error!(%error, "closing the overdue questions failed");
        }
        self.store.wake_schedules(now, None).await?;
        self.store.wake_workflow_call_parents(now).await?;
        Ok(self.store.resumable_sources(now)?)
    }

    /// [`Engine::drive_source_runs`], a failure logged: the runs stay queued for the next drive.
    async fn resume_source(&self, source: &str) -> u64 {
        self.drive_source_runs(source)
            .await
            .unwrap_or_else(|error| {
                tracing::error!(%error, source, "resuming the runs of a source failed");
                0
            })
    }

    /// Drives every source with a run to go on with, one after the other; returns how many runs
    /// finished.
    async fn drive_resumable_runs(&self) -> Result<u64, EngineError> {
        let mut finished = 0;
        for source in self.wake_resumable().await? {
            finished += self.resume_source(&source).await;
        }
        Ok(finished)
    }

    /// [`Engine::drain_runs`], calling `before_finish` before each run is finished (tests).
    #[cfg(test)]
    pub(crate) async fn drain_with(
        &self,
        before_finish: &drive::BeforeFinish,
    ) -> Result<u64, EngineError> {
        self.drive(&drive::SOURCES, Some(before_finish), None).await
    }

    /// [`Engine::drain_runs`], calling `before_step` before each step is run (tests).
    #[cfg(test)]
    pub(crate) async fn drain_stopping(
        &self,
        before_step: &drive::BeforeStep,
    ) -> Result<u64, EngineError> {
        self.drive(&drive::SOURCES, None, Some(before_step)).await
    }
}

/// A note run's state as the owner and Bosco see it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NoteRun {
    pub admission_id: i64,
    pub run_id: String,
    /// The run's state (`queued`, `succeeded`, `failed`, ...); `None` when it cannot be read.
    pub state: Option<String>,
    /// The tasks its steps created.
    pub task_ids: Vec<String>,
}

/// What running a note did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NoteSubmitted {
    /// A new note: its run, after the drain.
    Started(NoteRun),
    /// The same note (same workflow, reference and text) was already admitted: no new run.
    Duplicate(NoteRun),
    /// The reference was already used for this workflow with another text: refused.
    Conflict,
    /// The workflow takes no note now, for the reason the [`Refusal`] gives. Nothing was
    /// written.
    Refused(Refusal),
}

impl Engine {
    /// Admits the owner's note (`reference`, `text`) for `workflow` alone, as an
    /// `owner.note@1` event from the owner source, then drains. A workflow that takes no note
    /// now is [`NoteSubmitted::Refused`] before anything is written; a field out of bounds is
    /// [`EngineError::Invalid`].
    pub async fn run_owner_note(
        &self,
        workflow: &str,
        reference: &str,
        text: &str,
        items: Option<Vec<String>>,
    ) -> Result<NoteSubmitted, EngineError> {
        let admitted = self.admit_note(workflow, reference, text, items).await?;
        match admitted {
            NoteAdmission::Refused(refusal) => Ok(NoteSubmitted::Refused(refusal)),
            NoteAdmission::Admitted(admission_id) => {
                self.resume_source(crate::notes::SOURCE).await;
                Ok(NoteSubmitted::Started(
                    self.note_run(admission_id, workflow)?,
                ))
            }
            NoteAdmission::Duplicate(admission_id) => {
                self.resume_source(crate::notes::SOURCE).await;
                Ok(NoteSubmitted::Duplicate(
                    self.note_run(admission_id, workflow)?,
                ))
            }
            NoteAdmission::Conflict => Ok(NoteSubmitted::Conflict),
        }
    }

    /// Admits a note, leaving its run queued.
    async fn admit_note(
        &self,
        workflow: &str,
        reference: &str,
        text: &str,
        items: Option<Vec<String>>,
    ) -> Result<NoteAdmission, EngineError> {
        let now = self.clock_now_ms()?;
        // Dated to the second.
        let occurred = instant::text(now - now.rem_euclid(1_000))
            .ok_or_else(|| EngineError::Store("the clock is out of range".into()))?;
        let event = crate::notes::event(workflow, reference, text, items.as_deref(), occurred)
            .map_err(EngineError::Invalid)?;
        Ok(self
            .store
            .admit_owner_note(event, workflow.to_owned(), now)
            .await?)
    }

    /// The run of note admission `admission_id` for `workflow`, with the tasks it created.
    fn note_run(&self, admission_id: i64, workflow: &str) -> Result<NoteRun, EngineError> {
        let run_id = crate::ids::event_run(admission_id, workflow);
        let detail = self.run(&run_id)?;
        let task_ids = detail
            .as_ref()
            .map(|detail| {
                detail
                    .path
                    .iter()
                    .map(|step| crate::ids::step_task(&run_id, &step.node_id, step.iteration))
                    .filter(|id| matches!(self.task(id), Ok(Some(_))))
                    .collect()
            })
            .unwrap_or_default();
        Ok(NoteRun {
            admission_id,
            state: detail.map(|detail| detail.item.state),
            run_id,
            task_ids,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;

#[cfg(any(test, all(feature = "test-support", bosco_test_support)))]
impl Engine {
    /// Admits the sample invoice's event, then drains as after a note.
    pub async fn submit_sample_invoice(
        &self,
        invoice: &crate::test_support::sample::SampleInvoice,
    ) -> Result<crate::test_support::sample::Submitted, EngineError> {
        use crate::test_support::sample::Submitted;
        let admitted = self
            .store
            .admit_sample(invoice.event(), self.clock_now_ms()?)
            .await?;
        let runs_finished = self.resume_source(crate::notes::SOURCE).await;
        Ok(match admitted {
            (admission_id, false) => Submitted::Admitted {
                admission_id,
                runs_finished,
            },
            (admission_id, true) => Submitted::Duplicate {
                admission_id,
                runs_finished,
            },
        })
    }
}
