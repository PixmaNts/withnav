//! Bosco learns from a conversation once it is over: a model reads what the owner said since the last
//! reading and proposes the few lasting things it teaches about him, the host checks them
//! ([`reading`]) and keeps them at once in the owner's memory ([`crate::persona_memory`]), where he
//! sees, corrects and forgets them. Nothing is asked of him and nothing is announced. The host
//! answers for his consent, for what is stored and for what the pages say of it; which lessons are
//! worth keeping is the model's choice.
//!
//! The serving host looks at every persona's conversations each [`EVERY`]. One is read when its
//! last turn ended [`SOON`] ago, because he may be done with it: the same answer says whether he is.
//! If so its lessons are kept at once; if not they are held, and kept without another call when the
//! conversation has rested for the time of the settings. Anything said meanwhile drops what was
//! held: the next reading covers it all. A message whose lessons were kept is never read
//! again, a restart included ([`ledger`]).
//!
//! A model chooses its lessons against what is known when it is asked. Two conversations held
//! together therefore taught the same taste twice, in other words (seen in a trial, 2026-12-23): when
//! what is known changed before the lessons are kept, the reading is made again, once, with what is
//! known then.
//!
//! Only a conversation that holds words of the owner is read: a mission, a delegation and a
//! workflow's agent step hold none. What was said before Bosco first looked is never read. Nor is
//! what was said while the learning was off: the date to read from is the moment it is switched on
//! ([`switch`]). Switching it off ends the reading under way and drops what waited, and nothing is
//! kept of a reading that began under other settings.
//!
//! A reading that fails is tried again after 5 minutes, 30 minutes and 2 hours, then those messages
//! are given up. The owner is told nothing; the fault is listed with the services that do not
//! answer (`GET /api/v1/outages`) until a reading succeeds.

pub(crate) mod ledger;
mod model;
mod reading;

use std::sync::{Arc, Weak};
use std::time::Duration;

use assistant_api::admin::AdminMemoryWrite;
use withnav_harness::session::SessionId;
use withnav_harness::session::store::ListedSession;

use crate::persona_host::HostCore;
use crate::persona_memory::PersonaMemory;
use crate::personas::Persona;
use crate::settings::MemorySettings;
use ledger::{Held, Ledger, Row};
pub use ledger::{LearningFault, Usage};
pub(crate) use model::assigned;
use reading::Said;

/// Between two looks.
const EVERY: Duration = Duration::from_secs(30);
/// How long after the last message a conversation may be over: long enough for an ordinary answer
/// not to cost a reading each time, short enough for « Bosco a retenu » to follow the thanks.
const SOON: Duration = Duration::from_secs(120);
/// How long a failed reading waits before each new try; there is none after the last.
const RETRIES: [Duration; 3] = [
    Duration::from_secs(5 * 60),
    Duration::from_secs(30 * 60),
    Duration::from_secs(2 * 60 * 60),
];

fn millis(time: Duration) -> i64 {
    i64::try_from(time.as_millis()).unwrap_or(i64::MAX)
}

fn date(ms: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .ok()
        .and_then(|at| {
            at.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_default()
}

/// Looks at the conversations for as long as the host lives.
pub(crate) async fn run(core: Weak<HostCore>) {
    loop {
        let Some(live) = core.upgrade() else {
            return;
        };
        look(&live).await;
        drop(live);
        tokio::time::sleep(EVERY).await;
    }
}

/// Runs `work` over the ledger, off the runtime.
async fn ledger<T: Send + 'static>(
    core: &HostCore,
    work: impl FnOnce(&Ledger) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let data_dir = core.dirs.data_dir.clone();
    tokio::task::spawn_blocking(move || work(&Ledger::open(&data_dir)?))
        .await
        .map_err(|error| error.to_string())?
}

/// The last fault of the readings, if none succeeded since.
pub(crate) async fn fault(core: &HostCore) -> Result<Option<LearningFault>, String> {
    ledger(core, Ledger::fault).await
}

pub(crate) async fn usage(core: &HostCore) -> Result<Usage, String> {
    let now = core.engine.current_time_ms();
    ledger(core, move |ledger| ledger.usage(now)).await
}

/// Reads the conversations that may be over now, one after the other.
pub(crate) async fn look(core: &Arc<HostCore>) {
    if let Err(error) = look_at_all(core).await {
        tracing::error!(%error, "looking for finished conversations failed");
    }
}

/// Where the owner's switch and the readings meet.
pub(crate) struct Switch {
    /// Held while the switch moves, and while what a reading brought is written: neither ever
    /// happens in the middle of the other.
    moving: tokio::sync::Mutex<()>,
    /// Counts the times the learning was switched off; a reading under way ends at the next.
    stops: tokio::sync::watch::Sender<u64>,
}

impl Default for Switch {
    fn default() -> Self {
        Self {
            moving: Default::default(),
            stops: tokio::sync::watch::Sender::new(0),
        }
    }
}

/// Writes the memory's switches as [`crate::settings::write_memory`] does, and starts or stops the
/// learning with them.
pub(crate) async fn switch(
    core: &HostCore,
    request: &AdminMemoryWrite,
) -> Result<Option<String>, String> {
    let _moving = core.learning.moving.lock().await;
    let (was, _) = crate::settings::read_memory(&core.dirs.config_dir)?;
    if !was.learn {
        // Switched off by hand in the file, maybe, since the last look.
        ledger(core, Ledger::stop).await?;
    }
    let refused = crate::settings::write_memory(&core.dirs.config_dir, request)?;
    if refused.is_some() {
        return Ok(refused);
    }
    if request.learn {
        let now = core.engine.current_time_ms();
        ledger(core, move |ledger| ledger.resume(now)).await?;
    } else {
        core.learning.stops.send_modify(|stops| *stops += 1);
        ledger(core, Ledger::stop).await?;
    }
    Ok(None)
}

async fn look_at_all(core: &Arc<HostCore>) -> Result<(), String> {
    let now = core.engine.current_time_ms();
    let stops = core.learning.stops.subscribe();
    let moving = core.learning.moving.lock().await;
    let (settings, _) = crate::settings::read_memory(&core.dirs.config_dir)?;
    if !settings.learn {
        return ledger(core, |ledger| {
            ledger.stop()?;
            ledger.recovered()
        })
        .await;
    }
    let (since, mut rows) = ledger(core, move |ledger| {
        ledger.resume(now)?;
        Ok((ledger.since(now)?, ledger.rows()?))
    })
    .await?;
    drop(moving);
    for (persona, service) in &core.services {
        // A persona deleted since the start keeps its service until the next one.
        if core.live.current().definition(persona).is_none() {
            continue;
        }
        let Some(workspace) = core.roots.get(persona).and_then(|root| root.to_str()) else {
            continue;
        };
        for listed in service.history().list(workspace).await? {
            if listed.child_link.is_some() {
                continue;
            }
            let look = Look {
                core,
                persona,
                service,
                now,
                since,
                settings,
                stops: stops.clone(),
            };
            let id = listed.meta.id;
            let row = rows.remove(&id.to_string()).unwrap_or_default();
            match look.at(&listed, row).await {
                // One provider's fault is every conversation's: the others wait for the next look.
                Ok(Went::Failed | Went::Stopped) => return Ok(()),
                Ok(Went::Fine) => {}
                Err(error) => {
                    tracing::error!(%error, conversation = %id, "a conversation could not be read");
                }
            }
        }
    }
    Ok(())
}

enum Went {
    Fine,
    Failed,
    /// The settings are no longer those this look began with: it ends, nothing more is written.
    Stopped,
}

enum Kept {
    Yes,
    /// What is known changed since the model was asked.
    KnownChanged,
    Stopped,
}

struct Look<'a> {
    core: &'a Arc<HostCore>,
    persona: &'a Persona,
    service: &'a withnav_harness::session::Service,
    now: i64,
    since: i64,
    settings: MemorySettings,
    stops: tokio::sync::watch::Receiver<u64>,
}

impl Look<'_> {
    /// Keeps the owner's switch still while something of this look is written; `None` when the
    /// settings are no longer those it began with, or the learning was off in between.
    async fn still(&self) -> Result<Option<tokio::sync::MutexGuard<'_, ()>>, String> {
        let moving = self.core.learning.moving.lock().await;
        let (settings, _) = crate::settings::read_memory(&self.core.dirs.config_dir)?;
        let now = self.now;
        let since = ledger(self.core, move |ledger| ledger.since(now)).await?;
        Ok((settings == self.settings && since == self.since).then_some(moving))
    }

    /// Saves where the conversation stands; `false` when this look has to end.
    async fn note(&self, id: SessionId, row: &Row) -> Result<bool, String> {
        let Some(_moving) = self.still().await? else {
            return Ok(false);
        };
        self.save(id, row).await?;
        Ok(true)
    }

    async fn save(&self, id: SessionId, row: &Row) -> Result<(), String> {
        let (persona, row) = (self.persona.id().to_owned(), row.clone());
        ledger(self.core, move |ledger| {
            ledger.save(&id.to_string(), &persona, &row)
        })
        .await
    }

    /// What was said in the conversation after `after`, up to `through`, since Bosco learns.
    async fn said(&self, id: SessionId, after: u64, through: u64) -> Result<Vec<Said>, String> {
        let events = self
            .service
            .history()
            .replay(id, Some(after), through)
            .await?;
        Ok(events
            .iter()
            .filter_map(reading::said)
            .filter(|said| said.at >= self.since)
            .collect())
    }

    /// Whether a turn runs, or waits for the owner; a conversation nobody has open is stopped.
    async fn state(&self, id: SessionId) -> &'static str {
        self.service
            .routable_handle(id)
            .await
            .map_or("stopped", |handle| handle.actor_state())
    }

    async fn at(&self, listed: &ListedSession, mut row: Row) -> Result<Went, String> {
        let (id, last) = (listed.meta.id, listed.meta.last_seq);
        let state = self.state(id).await;
        if state == "running" {
            return Ok(Went::Fine);
        }
        let mut loaded = None;
        if row.seen_seq != last {
            let said = self.said(id, row.settled_seq, last).await?;
            // Without words of the owner there is nothing to read, whatever else happened.
            let mark = said
                .iter()
                .any(|said| said.owner)
                .then(|| said.last().map(|said| (said.seq, said.at)))
                .flatten();
            if mark != row.mark {
                row.held = None;
                row.attempts = 0;
                row.next_at = 0;
            }
            row.mark = mark;
            row.seen_seq = last;
            if !self.note(id, &row).await? {
                return Ok(Went::Stopped);
            }
            loaded = Some(said);
        }
        let Some((mark, said_at)) = row.mark else {
            return Ok(Went::Fine);
        };
        let quiet = self.now - said_at;
        let rested = quiet >= i64::from(self.settings.rest_minutes) * 60_000;
        // A question to the owner is still open: he is not done, only away.
        if quiet < millis(SOON) || self.now < row.next_at || (state == "waiting" && !rested) {
            return Ok(Went::Fine);
        }
        let mut again = false;
        loop {
            let held = match row.held.clone() {
                Some(held) => held,
                None => {
                    let said = match loaded.take() {
                        Some(said) => said,
                        None => self.said(id, row.settled_seq, last).await?,
                    };
                    let mut held = match self.read(&said, &mut row).await? {
                        Ok(held) => held,
                        Err(Went::Failed) if self.note(id, &row).await? => {
                            return Ok(Went::Failed);
                        }
                        Err(_) => return Ok(Went::Stopped),
                    };
                    // What was said during the reading belongs with it: the next one covers both.
                    let Some(meta) = self.service.history().meta(id).await? else {
                        return Ok(Went::Fine);
                    };
                    if self.state(id).await == "running"
                        || !self.said(id, mark, meta.last_seq).await?.is_empty()
                    {
                        return Ok(Went::Fine);
                    }
                    held.again = again;
                    row.held = Some(held.clone());
                    if !self.note(id, &row).await? {
                        return Ok(Went::Stopped);
                    }
                    held
                }
            };
            if !held.done && !rested {
                return Ok(Went::Fine);
            }
            match self.keep(id, mark, held, &mut row).await? {
                Kept::Yes => return Ok(Went::Fine),
                Kept::Stopped => return Ok(Went::Stopped),
                Kept::KnownChanged => again = true,
            }
        }
    }

    /// Keeps what a reading of the messages up to `mark` brought, and settles them.
    async fn keep(
        &self,
        id: SessionId,
        mark: u64,
        held: Held,
        row: &mut Row,
    ) -> Result<Kept, String> {
        let Some(_moving) = self.still().await? else {
            return Ok(Kept::Stopped);
        };
        let mut lessons = held.lessons;
        lessons.truncate(reading::MAX_LESSONS.saturating_sub(row.kept) as usize);
        let chosen_against = (!held.again && !lessons.is_empty()).then_some(held.known);
        let before = row.clone();
        let brought = u32::try_from(lessons.len()).unwrap_or(u32::MAX);
        // Settled first: a stop of the host in between loses these lessons, where the other order
        // would keep them twice and bring back one the owner erased since.
        row.held = None;
        row.mark = None;
        row.settled_seq = mark;
        row.kept += brought;
        self.save(id, row).await?;
        let memory = PersonaMemory::new(Arc::clone(self.core));
        let learned = memory
            .learn(self.persona, id.to_string(), lessons, chosen_against)
            .await;
        match learned {
            Ok(Some(kept)) => row.kept = before.kept + kept,
            Ok(None) => {
                *row = before.clone();
                row.held = None;
            }
            Err(error) => {
                self.save(id, &before).await?;
                return Err(error.to_string());
            }
        }
        self.save(id, row).await?;
        if row.kept < before.kept + brought {
            // A lesson that was not kept may repeat what the owner erased meanwhile.
            ledger(self.core, Ledger::empty_journal).await?;
        }
        if row.mark.is_some() {
            return Ok(Kept::KnownChanged);
        }
        // Deleted meanwhile: its words must not stay behind it.
        if !self.service.history().exists(id).await? {
            memory
                .conversation_deleted(id.to_string())
                .await
                .map_err(|error| error.to_string())?;
        }
        Ok(Kept::Yes)
    }

    /// One reading of `said`. [`Went::Failed`] leaves in `row` when to try again, or that these
    /// messages are given up; [`Went::Stopped`] leaves nothing.
    async fn read(&self, said: &[Said], row: &mut Row) -> Result<Result<Held, Went>, String> {
        let most = reading::MAX_LESSONS.saturating_sub(row.kept);
        if most == 0 {
            return Ok(Ok(Held {
                done: true,
                lessons: Vec::new(),
                known: String::new(),
                again: false,
            }));
        }
        let before = PersonaMemory::new(Arc::clone(self.core))
            .before_reading(self.persona)
            .await
            .map_err(|error| error.to_string())?;
        let answer = model::ask(
            self.core,
            self.persona,
            reading::instructions(most),
            reading::input(said, &before.entries),
            self.stops.clone(),
        )
        .await;
        let now = self.now;
        if !answer.model.is_empty() {
            let (model, tokens) = (answer.model, answer.tokens);
            ledger(self.core, move |ledger| ledger.count(now, &model, tokens)).await?;
        }
        let read = answer.text.and_then(|text| {
            reading::accept(&text, said, &before.entries).ok_or(model::Fault::Malformed)
        });
        match read {
            Ok(read) => {
                ledger(self.core, Ledger::recovered).await?;
                Ok(Ok(Held {
                    done: read.done,
                    lessons: read.lessons,
                    known: before.stamp,
                    again: false,
                }))
            }
            Err(model::Fault::Stopped) => Ok(Err(Went::Stopped)),
            Err(fault) => {
                ledger(self.core, move |ledger| {
                    ledger.failed(date(now), fault.as_str())
                })
                .await?;
                match RETRIES.get(row.attempts as usize) {
                    Some(wait) => row.next_at = now + millis(*wait),
                    None => {
                        if let Some((mark, _)) = row.mark.take() {
                            row.settled_seq = mark;
                        }
                    }
                }
                row.attempts += 1;
                Ok(Err(Went::Failed))
            }
        }
    }
}
