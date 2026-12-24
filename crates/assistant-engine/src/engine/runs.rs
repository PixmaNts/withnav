//! Running workflows: drain the queued runs the engine drives; admit one owner's note for one
//! named workflow and run it; and, in a demo home, admit one synthetic invoice and run the
//! workflows it triggers.

use assistant_api::input::Admission;

use super::{Engine, EngineError};
use crate::admission::ParsedEvent;
use crate::demo::{self, invoices::DemoInvoice};
use crate::workers::drive;
use std::time::Duration;

/// The longest the event-run worker sleeps between two drives.
pub(crate) const MAX_EVENT_SLEEP: Duration = Duration::from_secs(60);

/// What submitting a sample invoice did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InvoiceSubmitted {
    /// A new event: its admission id, and the runs the drain after it finished.
    Admitted {
        admission_id: i64,
        runs_finished: u64,
    },
    /// The same invoice (same reference, same fields) was already admitted: no new event. Runs a
    /// stopped process left queued are driven all the same.
    Duplicate {
        admission_id: i64,
        runs_finished: u64,
    },
    /// The reference was already admitted with other fields: refused, recorded as a conflict.
    Conflict,
    /// This home is not a demo home: sample invoices are refused there.
    NotDemo,
}

impl Engine {
    /// Requeue the expired claims of the runs the engine drives, then run every queued one to its
    /// end; returns how many runs finished. Called at `bosco serve` start and after each
    /// sample invoice: there is no background scheduler.
    pub async fn drain_runs(&self) -> Result<u64, EngineError> {
        let finished = drive::drain(
            &self.store,
            self.clock.clone(),
            self.ports(),
            &drive::SOURCES,
            &self.rules(),
            None,
            None,
        )
        .await;
        self.call_settled.notify_waiters();
        finished
    }

    /// [`Engine::drain_runs`] for a host that has just started, then once more as soon as the
    /// claims still held on driven runs have expired: a run a stopped process left claimed
    /// (mid-step, or with an MCP call recorded as dispatching) is recovered then, without waiting
    /// for the next note. The runs of the HTTP sources, stopped ones included, are recovered the
    /// same way. One recovery pass, no more; returns how many runs finished.
    pub async fn drain_at_startup(&self) -> Result<u64, EngineError> {
        let mut finished = self.drain_runs().await? + self.drive_resumable_runs().await?;
        let Some(expiry) = drive::claims_expire_at(&self.store)? else {
            return Ok(finished);
        };
        // Read on the engine's clock, a second at most between readings.
        loop {
            let now = crate::run::clock_ms(self.clock.as_ref())
                .map_err(|error| EngineError::Store(format!("run: {error:?}")))?;
            if now >= expiry {
                break;
            }
            let wait = u64::try_from(expiry - now).unwrap_or(0).min(1_000);
            tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
        }
        finished += self.drain_runs().await? + self.drive_resumable_runs().await?;
        Ok(finished)
    }

    /// [`Engine::drain_runs`] after an admission: the event is stored whatever the drain does, so
    /// a drain error is logged and its runs stay queued for the next drain (0 finished).
    /// Only the runs of notes and demonstration invoices: the clock's are its worker's.
    async fn drain_logged(&self) -> u64 {
        drive::drain(
            &self.store,
            self.clock.clone(),
            self.ports(),
            &drive::EVENT_SOURCES,
            &self.rules(),
            None,
            None,
        )
        .await
        .unwrap_or_else(|error| {
            tracing::error!(%error, "draining runs after an admission failed; they stay queued");
            0
        })
    }

    /// Drives the runs of notes and demonstration events, those resumed by an answer or left
    /// queued by a stopped process included; returns how many finished. Also expires overdue ask
    /// cards on the way, so a run that waited for an owner who never answered resumes on its own.
    pub async fn drive_event_runs(&self) -> Result<u64, EngineError> {
        drive::drain(
            &self.store,
            self.clock.clone(),
            self.ports(),
            &drive::EVENT_SOURCES,
            &self.rules(),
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
            &self.rules(),
            None,
            None,
        )
        .await;
        self.call_settled.notify_waiters();
        finished
    }

    /// Drives the runs of notes, demonstration events and persona calls, and resumes those of
    /// every source (`resumable_sources`), for as long as the host serves: a run goes on as soon
    /// as its card is answered or the workflow it called ends, whatever started it, an overdue
    /// card expires on the same tick, and a call a persona just admitted runs at once.
    ///
    /// Each drive is a task of its own, so a slow step delays no answer; they end with this
    /// future. Several may look at one source: a run is claimed by one of them at a time.
    pub async fn run_event_runs(self) {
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
                    tracing::error!(%error, "driving the runs of notes and demonstrations failed");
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
                .and_then(|ms| u64::try_from(ms).ok())
                .map_or(now + MAX_EVENT_SLEEP, |ms| {
                    (std::time::UNIX_EPOCH + Duration::from_millis(ms)).min(now + MAX_EVENT_SLEEP)
                });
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
            &self.rules(),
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
            &self.rules(),
            None,
            Some(before_step),
        )
        .await
    }

    /// Admit `invoice` as a `demo.invoice@1` event from the demonstration source, then drain.
    /// Refused ([`InvoiceSubmitted::NotDemo`]) unless this engine.db is in a demo home; a field
    /// out of bounds is [`EngineError::Invalid`], with nothing written.
    pub async fn submit_demo_invoice(
        &self,
        invoice: &DemoInvoice,
    ) -> Result<InvoiceSubmitted, EngineError> {
        if !demo::marker(self.store.path()).is_file() {
            return Ok(InvoiceSubmitted::NotDemo);
        }
        let bytes = invoice.event().map_err(EngineError::Invalid)?;
        let event = ParsedEvent::parse(&bytes)
            .map_err(|_| EngineError::Store("a sample invoice did not parse".into()))?;
        match self
            .store
            .admit_demo_event(event, self.clock.clone())
            .await?
        {
            Admission::Admitted { admission_id } => Ok(InvoiceSubmitted::Admitted {
                admission_id,
                runs_finished: self.drain_logged().await,
            }),
            Admission::Duplicate { admission_id } => Ok(InvoiceSubmitted::Duplicate {
                admission_id,
                runs_finished: self.drain_logged().await,
            }),
            Admission::Conflict => Ok(InvoiceSubmitted::Conflict),
            other => Err(EngineError::Store(format!(
                "a sample invoice was not admitted: {other:?}"
            ))),
        }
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
    /// The workflow takes no note now: unknown, not enabled, without an active version, not
    /// subscribed to `owner.note@1`, or its persona paused. Nothing was written.
    Refused(String),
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
            Admission::Admitted { admission_id } => {
                self.drain_logged().await;
                Ok(NoteSubmitted::Started(
                    self.note_run(admission_id, workflow)?,
                ))
            }
            Admission::Duplicate { admission_id } => {
                self.drain_logged().await;
                Ok(NoteSubmitted::Duplicate(
                    self.note_run(admission_id, workflow)?,
                ))
            }
            Admission::Conflict => Ok(NoteSubmitted::Conflict),
            Admission::Invalid { errors } => Ok(NoteSubmitted::Refused(errors.join("; "))),
            other => Err(EngineError::Store(format!(
                "a note was not admitted: {other:?}"
            ))),
        }
    }

    /// The run of note admission `admission_id` for `workflow`, with the tasks it created.
    fn note_run(&self, admission_id: i64, workflow: &str) -> Result<NoteRun, EngineError> {
        let run_id = format!("event:{admission_id}:{workflow}");
        let detail = self.run(&run_id)?;
        let task_ids = detail
            .as_ref()
            .map(|detail| {
                detail
                    .path
                    .iter()
                    .map(|step| format!("run:{run_id}:{}:{}", step.node_id, step.iteration))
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
