//! Running workflows: drain the queued runs the engine drives; admit one owner's note for one
//! named workflow and run it; and, in a demo home, admit one synthetic invoice and run the
//! workflows it triggers.

use assistant_api::input::Admission;
use assistant_api::web::{Page, PathStep, RunDetail, RunItem, RunQuery};
use assistant_core::time::instant;

use super::query::{cursor, diagnostic, limit};
use super::{Engine, EngineError};
use crate::admission::ParsedEvent;
use crate::history::projection;
use crate::refusal::Refusal;
use crate::store::notes::NoteAdmission;
use crate::store::workflow_views::RunFilter;
use crate::store::{RUN_STATES, run_state};
use crate::workers::drive;
use std::time::Duration;

/// The longest the event-run worker sleeps between two drives.
pub(crate) const MAX_EVENT_SLEEP: Duration = Duration::from_secs(60);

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

    /// Requeue the expired claims of the runs the engine drives, then run every queued one to its
    /// end; returns how many runs finished. Called at `bosco serve` start; the workers that wake
    /// runs later drain those of their own source.
    pub async fn drain_runs(&self) -> Result<u64, EngineError> {
        let finished = drive::drain(
            &self.store,
            self.clock.clone(),
            self.ports(),
            &drive::SOURCES,
            None,
            None,
        )
        .await;
        self.call_settled.notify_waiters();
        finished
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

    /// [`Engine::drain_runs`] after an admission: the event is stored whatever the drain does, so
    /// a drain error is logged and its runs stay queued for the next drain (0 finished).
    /// Only the runs of notes: the clock's are its worker's.
    async fn drain_logged(&self) -> u64 {
        drive::drain(
            &self.store,
            self.clock.clone(),
            self.ports(),
            &drive::EVENT_SOURCES,
            None,
            None,
        )
        .await
        .unwrap_or_else(|error| {
            tracing::error!(%error, "draining runs after an admission failed; they stay queued");
            0
        })
    }

    /// Drives the runs of notes, those resumed by an answer or left
    /// queued by a stopped process included; returns how many finished. Also expires overdue ask
    /// cards on the way, so a run that waited for an owner who never answered resumes on its own.
    pub async fn drive_event_runs(&self) -> Result<u64, EngineError> {
        drive::drain(
            &self.store,
            self.clock.clone(),
            self.ports(),
            &drive::EVENT_SOURCES,
            None,
            None,
        )
        .await
    }

    /// Drives the runs of the persona calls ([`Engine::call_workflow`]): admitted by a host tool,
    /// they belong to no other worker. Wakes the callers waiting on them; returns how many
    /// finished.
    pub async fn drive_call_runs(&self) -> Result<u64, EngineError> {
        let finished = drive::drain(
            &self.store,
            self.clock.clone(),
            self.ports(),
            &drive::CALL_SOURCES,
            None,
            None,
        )
        .await;
        self.call_settled.notify_waiters();
        finished
    }

    /// Drives the runs of notes and persona calls, and resumes those of
    /// every source (`resumable_sources`), for as long as the host serves: a run goes on as soon
    /// as its card is answered or the workflow it called ends, whatever started it, an overdue
    /// card expires on the same tick, and a call a persona just admitted runs at once.
    ///
    /// Each drive is a task of its own, so a slow step delays no answer; they end with this
    /// future. Several may look at one source: a run is claimed by one of them at a time.
    pub(crate) async fn run_event_runs(self) {
        let mut drives = tokio::task::JoinSet::new();
        loop {
            // Taken before the drives start: an answer or a call committed since is driven next.
            let answered = self.answers.notified();
            let called = self.calls.notified();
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
            let engine = self.clone();
            drives.spawn(async move {
                engine.drive_event_runs().await.unwrap_or_else(|error| {
                    tracing::error!(%error, "driving the runs of notes failed");
                    0
                })
            });
            let engine = self.clone();
            drives.spawn(async move {
                engine.drive_call_runs().await.unwrap_or_else(|error| {
                    tracing::error!(%error, "driving the runs of persona calls failed");
                    0
                })
            });
            let now = self.clock.now();
            let wake = self
                .store
                .next_schedule()
                .ok()
                .flatten()
                .and_then(instant::to_system_time)
                .map_or(now + MAX_EVENT_SLEEP, |due| due.min(now + MAX_EVENT_SLEEP));
            tokio::select! {
                () = self.clock.wait_until(wake) => {}
                () = answered => {}
                () = called => {}
                () = self.store.schedule_changed.notified() => {}
            }
        }
    }

    /// Requeues what an expired question, a due instant or an ended call lets go on; the sources
    /// with a run to go on with.
    async fn wake_resumable(&self) -> Result<Vec<String>, EngineError> {
        let now = self.clock_now_ms()?;
        // One overdue question that cannot be closed must not hold the runs that can go on.
        if let Err(error) = self.store.expire_step_cards(now).await {
            tracing::error!(%error, "closing the overdue questions failed");
        }
        self.store.wake_schedules(now, None).await?;
        self.store.wake_workflow_call_parents(now).await?;
        Ok(self.store.resumable_sources(now)?)
    }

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
        drive::drain(
            &self.store,
            self.clock.clone(),
            self.ports(),
            &drive::SOURCES,
            Some(before_finish),
            None,
        )
        .await
    }

    /// [`Engine::drain_runs`], calling `before_step` before each step is run (tests).
    #[cfg(test)]
    pub(crate) async fn drain_stopping(
        &self,
        before_step: &drive::BeforeStep,
    ) -> Result<u64, EngineError> {
        drive::drain(
            &self.store,
            self.clock.clone(),
            self.ports(),
            &drive::SOURCES,
            None,
            Some(before_step),
        )
        .await
    }
}

/// A note run's state as the owner and the Coordinator see it.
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
    /// The reference was already used for this workflow with another text: refused, recorded
    /// as a conflict.
    Conflict,
    /// The workflow takes no note now, for the reason the [`Refusal`] gives. Nothing was
    /// written.
    Refused(Refusal),
}

/// Notes are admitted one at a time: a retry reads the first admission's time before it builds
/// the same event.
static NOTES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

impl Engine {
    /// Installs the owner source and the `owner.note@1` kind if absent.
    pub(crate) async fn install_owner_note(&self) -> Result<(), EngineError> {
        let kind = crate::notes::kind_definition().map_err(EngineError::Store)?;
        Ok(self.store.install_owner_note(kind).await?)
    }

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
        self.install_owner_note().await?;
        if let Some(reason) = self.store.note_refusal(workflow.to_owned())? {
            return Ok(NoteSubmitted::Refused(reason));
        }
        let _one = NOTES.lock().await;
        let id = crate::notes::event_id(workflow, reference);
        let occurred = match self.store.note_occurred(id)? {
            Some(first) => first,
            None => time::OffsetDateTime::from(self.clock.now())
                .replace_nanosecond(0)
                .ok()
                .and_then(|t| {
                    t.format(&time::format_description::well_known::Rfc3339)
                        .ok()
                })
                .ok_or_else(|| EngineError::Store("the clock is out of range".into()))?,
        };
        let bytes = crate::notes::event(workflow, reference, text, items.as_deref(), &occurred)
            .map_err(EngineError::Invalid)?;
        let event = ParsedEvent::parse(&bytes)
            .map_err(|_| EngineError::Store("a note did not parse".into()))?;
        let admitted = self
            .store
            .admit_owner_note(event, workflow.to_owned(), self.clock.clone())
            .await?;
        match admitted {
            NoteAdmission::Refused(refusal) => Ok(NoteSubmitted::Refused(refusal)),
            NoteAdmission::Answered(Admission::Admitted { admission_id }) => {
                self.drain_logged().await;
                Ok(NoteSubmitted::Started(
                    self.note_run(admission_id, workflow)?,
                ))
            }
            NoteAdmission::Answered(Admission::Duplicate { admission_id }) => {
                self.drain_logged().await;
                Ok(NoteSubmitted::Duplicate(
                    self.note_run(admission_id, workflow)?,
                ))
            }
            NoteAdmission::Answered(Admission::Conflict) => Ok(NoteSubmitted::Conflict),
            NoteAdmission::Answered(other) => Err(EngineError::Store(format!(
                "a note was not admitted: {other:?}"
            ))),
        }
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

#[cfg(any(test, all(feature = "test-support", assistant_test_support)))]
impl Engine {
    /// Admits the sample invoice's event, then drains as after a note.
    pub async fn submit_sample_invoice(
        &self,
        invoice: &crate::test_support::sample::SampleInvoice,
    ) -> Result<crate::test_support::sample::Submitted, EngineError> {
        use crate::test_support::sample::{self, Submitted};
        let admitted = self
            .store
            .admit_sample(sample::parsed(&invoice.event())?, self.clock.clone())
            .await?;
        match admitted {
            Admission::Admitted { admission_id } => Ok(Submitted::Admitted {
                admission_id,
                runs_finished: self.drain_logged().await,
            }),
            Admission::Duplicate { admission_id } => Ok(Submitted::Duplicate {
                admission_id,
                runs_finished: self.drain_logged().await,
            }),
            Admission::Conflict => Ok(Submitted::Conflict),
            other => Err(EngineError::Store(format!(
                "a sample invoice was not admitted: {other:?}"
            ))),
        }
    }
}
