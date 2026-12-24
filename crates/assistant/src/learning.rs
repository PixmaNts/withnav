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
//! Each write is made under [`HostCore::memory_writes`], after the same checks made again there
//! ([`Look::hold`]): the owner may have switched the learning off, deleted the conversation or
//! forgotten an entry while the model answered. What a reading brought is dropped when an entry it
//! was shown is gone since: its sentences may repeat it.
//!
//! A model chooses its lessons against what is known when it is asked. Two conversations held
//! together therefore taught the same taste twice, in other words (seen in a trial, 2026-12-23): when
//! what is known changed before the lessons are kept, the reading is made again, once, with what is
//! known then.
//!
//! Only a conversation that holds words of the owner is read: a mission, a delegation and a
//! workflow's agent step hold none. What was said before Bosco first looked is never read. Nor is
//! what was said while the learning was off: each conversation is read from the event it stood at
//! when it is switched on ([`start`]). Switching it off ends the reading under way and drops what
//! waited, and nothing is kept of a reading that began under other settings.
//!
//! A reading that fails is tried again after 5 minutes, 30 minutes and 2 hours, then those messages
//! are given up. The owner is told nothing; the fault is listed with the services that do not
//! answer (`GET /api/v1/outages`) until a reading succeeds.

pub(crate) mod ledger;
pub(crate) mod model;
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
pub(crate) async fn ledger<T: Send + 'static>(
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

/// The folder `persona`'s conversations are in.
fn workspace(core: &HostCore, persona: &Persona) -> Option<String> {
    core.root(persona)?.to_str().map(str::to_owned)
}

/// Starts the learning, if it was off, from what is said from now on. A conversation is settled at
/// its last event, an order no clock can blur: a message recorded in the millisecond of the switch
/// was read (observed on 2026-12-23). The date alone covers the conversations not listed
/// here, those of a folder their persona has left.
async fn start(core: &HostCore) -> Result<(), String> {
    if !ledger(core, Ledger::stopped).await? {
        return Ok(());
    }
    let mut ends = Vec::new();
    for (persona, service) in &core.services() {
        let Some(workspace) = workspace(core, persona) else {
            continue;
        };
        let listed = service.history().list(&workspace).await?;
        ends.extend(
            listed
                .into_iter()
                .filter(|listed| listed.child_link.is_none())
                .map(|listed| {
                    let id = listed.meta.id.to_string();
                    (id, persona.id().to_owned(), listed.meta.last_seq)
                }),
        );
    }
    let now = core.engine.current_time_ms();
    ledger(core, move |ledger| ledger.resume(now, &ends)).await
}

/// Writes the memory's switches as [`crate::settings::write_memory`] does, and starts or stops the
/// learning with them.
pub(crate) async fn switch(
    core: &HostCore,
    request: &AdminMemoryWrite,
) -> Result<Option<String>, String> {
    let _writes = core.memory_writes.lock().await;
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
        start(core).await?;
    } else {
        core.learning_stops.send_modify(|stops| *stops += 1);
        ledger(core, Ledger::stop).await?;
    }
    Ok(None)
}

async fn look_at_all(core: &Arc<HostCore>) -> Result<(), String> {
    // Before any reading, and whether the learning is on or not.
    if let Err(error) = PersonaMemory::new(Arc::clone(core)).finish_erasing().await {
        tracing::error!(%error, "what the owner erased may still be on the disk");
    }
    let now = core.engine.current_time_ms();
    let stops = core.learning_stops.subscribe();
    let writes = core.memory_writes.lock().await;
    let (settings, _) = crate::settings::read_memory(&core.dirs.config_dir)?;
    if !settings.learn {
        return ledger(core, |ledger| {
            ledger.stop()?;
            ledger.recovered()
        })
        .await;
    }
    start(core).await?;
    let (since, mut rows) =
        ledger(core, move |ledger| Ok((ledger.since(now)?, ledger.rows()?))).await?;
    drop(writes);
    for (persona, service) in &core.services() {
        // A persona deleted since the start keeps its service until the next one.
        if core.live.current().definition(persona).is_none() {
            continue;
        }
        let Some(workspace) = workspace(core, persona) else {
            continue;
        };
        for listed in service.history().list(&workspace).await? {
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
    /// Nothing more to do with this conversation in this look.
    Fine,
    Failed,
    /// The settings are no longer those this look began with: it ends, nothing more is written.
    Stopped,
}

enum Kept {
    Ended(Went),
    /// What is known changed since the model was asked.
    KnownChanged,
}

type Writes<'a> = tokio::sync::MutexGuard<'a, ()>;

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
    /// The lock to write something of conversation `id` under, while the ledger holds it as `stored`.
    /// Else what this look does instead: [`Went::Stopped`] when the settings are no longer those it
    /// began with, or the learning was off in between; [`Went::Fine`] when the owner deleted the
    /// conversation, or dropped what waited there by forgetting an entry.
    async fn hold(&self, id: SessionId, stored: &Row) -> Result<Result<Writes<'_>, Went>, String> {
        let writes = self.core.memory_writes.lock().await;
        let (settings, _) = crate::settings::read_memory(&self.core.dirs.config_dir)?;
        let (now, session) = (self.now, id.to_string());
        let (since, deleted, row) = ledger(self.core, move |ledger| {
            Ok((
                ledger.since(now)?,
                ledger.is_deleted(&session)?,
                ledger.row(&session)?,
            ))
        })
        .await?;
        if settings != self.settings || since != self.since {
            return Ok(Err(Went::Stopped));
        }
        if deleted || row != *stored || !self.service.history().exists(id).await? {
            return Ok(Err(Went::Fine));
        }
        Ok(Ok(writes))
    }

    /// Saves where the conversation stands, `stored` until now. `shown` are the entries the model
    /// was given, when `row` holds what it answered: nothing is stored once one is gone.
    async fn note(
        &self,
        id: SessionId,
        stored: &mut Row,
        row: &Row,
        shown: Vec<String>,
    ) -> Result<Result<(), Went>, String> {
        let writes = match self.hold(id, stored).await? {
            Ok(writes) => writes,
            Err(went) => return Ok(Err(went)),
        };
        let memory = PersonaMemory::new(Arc::clone(self.core));
        let still = memory.still_read(self.persona, shown).await;
        if !still.map_err(|error| error.to_string())? {
            return Ok(Err(Went::Fine));
        }
        self.save(&writes, id, row).await?;
        *stored = row.clone();
        Ok(Ok(()))
    }

    async fn save(&self, _writes: &Writes<'_>, id: SessionId, row: &Row) -> Result<(), String> {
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
            // Not one of the same millisecond: it may have been said while the learning was off.
            .filter(|said| said.at > self.since)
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
        let mut stored = row.clone();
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
            if let Err(went) = self.note(id, &mut stored, &row, Vec::new()).await? {
                return Ok(went);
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
                    // No model is given what nothing could be kept of.
                    match self.hold(id, &stored).await? {
                        Ok(writes) => drop(writes),
                        Err(went) => return Ok(went),
                    }
                    let (mut held, shown) = match self.read(&said, &mut row).await? {
                        Ok(read) => read,
                        Err(Went::Failed) => {
                            let noted = self.note(id, &mut stored, &row, Vec::new()).await?;
                            return Ok(noted.err().unwrap_or(Went::Failed));
                        }
                        Err(went) => return Ok(went),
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
                    if let Err(went) = self.note(id, &mut stored, &row, shown).await? {
                        return Ok(went);
                    }
                    held
                }
            };
            if !held.done && !rested {
                return Ok(Went::Fine);
            }
            match self.keep(id, mark, held, &stored, &mut row).await? {
                Kept::Ended(went) => return Ok(went),
                Kept::KnownChanged => {
                    stored = row.clone();
                    again = true;
                }
            }
        }
    }

    /// Keeps what a reading of the messages up to `mark` brought, and settles them.
    async fn keep(
        &self,
        id: SessionId,
        mark: u64,
        held: Held,
        stored: &Row,
        row: &mut Row,
    ) -> Result<Kept, String> {
        // Held to the end: a deletion of the conversation comes before all of this or after it.
        let writes = match self.hold(id, stored).await? {
            Ok(writes) => writes,
            Err(went) => return Ok(Kept::Ended(went)),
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
        self.save(&writes, id, row).await?;
        let session = id.to_string();
        // What a restricted persona's model read is told to no other persona's.
        let restricted = self
            .core
            .live
            .current()
            .definition(self.persona)
            .is_some_and(|definition| definition.only_model);
        let lessons = lessons
            .into_iter()
            .map(|mut lesson| {
                lesson.only_persona |= restricted;
                lesson
            })
            .collect();
        let learned = PersonaMemory::new(Arc::clone(self.core))
            .learn(&writes, self.persona, session, lessons, chosen_against)
            .await;
        match learned {
            Ok(Some(kept)) => row.kept = before.kept + kept,
            Ok(None) => {
                *row = before.clone();
                row.held = None;
            }
            Err(error) => {
                self.save(&writes, id, &before).await?;
                return Err(error.to_string());
            }
        }
        self.save(&writes, id, row).await?;
        Ok(match row.mark {
            Some(_) => Kept::KnownChanged,
            None => Kept::Ended(Went::Fine),
        })
    }

    /// One reading of `said`, with the ids of the entries it was shown. [`Went::Failed`] leaves in
    /// `row` when to try again, or that these messages are given up; [`Went::Stopped`] leaves
    /// nothing.
    async fn read(
        &self,
        said: &[Said],
        row: &mut Row,
    ) -> Result<Result<(Held, Vec<String>), Went>, String> {
        let most = reading::MAX_LESSONS.saturating_sub(row.kept);
        if most == 0 {
            let nothing = Held {
                done: true,
                lessons: Vec::new(),
                known: String::new(),
                again: false,
            };
            return Ok(Ok((nothing, Vec::new())));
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
                let held = Held {
                    done: read.done,
                    lessons: read.lessons,
                    known: before.stamp,
                    again: false,
                };
                let shown = before.entries.into_iter().map(|entry| entry.id);
                Ok(Ok((held, shown.collect())))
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
