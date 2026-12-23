//! Bosco learns from a conversation once it is over: a model reads what the owner said since the last
//! reading and proposes the few lasting things it teaches about him, the host checks them
//! ([`reading`]) and keeps them at once in the owner's memory ([`crate::persona_memory`]), where he
//! sees, corrects and forgets them. Nothing is asked of him and nothing is announced.
//!
//! The serving host looks at every persona's conversations each [`EVERY`]. One is read when its
//! last turn ended [`SOON`] ago, because he may be done with it: the same answer says whether he is.
//! If so its lessons are kept at once; if not they are held, and kept without another call when the
//! conversation has rested for the time of the settings. Anything said meanwhile drops what was
//! held: the next reading covers it all. A message whose lessons were kept is never read
//! again, a restart included ([`ledger`]).
//!
//! Only a conversation that holds words of the owner is read: a mission, a delegation and a
//! workflow's agent step hold none. What was said before Bosco first looked, or while the learning
//! was off, is never read.
//!
//! A reading that fails is tried again after 5 minutes, 30 minutes and 2 hours, then those messages
//! are given up. The owner is told nothing; the fault is listed with the services that do not
//! answer (`GET /api/v1/outages`) until a reading succeeds.

pub(crate) mod ledger;
mod model;
mod reading;

use std::sync::{Arc, Weak};
use std::time::Duration;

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

async fn look_at_all(core: &Arc<HostCore>) -> Result<(), String> {
    let now = core.engine.current_time_ms();
    let (settings, _) = crate::settings::read_memory(&core.dirs.config_dir)?;
    if !settings.learn {
        return ledger(core, move |ledger| {
            ledger.start_from(now)?;
            ledger.recovered()
        })
        .await;
    }
    let (since, mut rows) =
        ledger(core, move |ledger| Ok((ledger.since(now)?, ledger.rows()?))).await?;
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
            };
            let id = listed.meta.id;
            let row = rows.remove(&id.to_string()).unwrap_or_default();
            match look.at(&listed, row).await {
                // One provider's fault is every conversation's: the others wait for the next look.
                Ok(Went::Failed) => return Ok(()),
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
}

struct Look<'a> {
    core: &'a Arc<HostCore>,
    persona: &'a Persona,
    service: &'a withnav_harness::session::Service,
    now: i64,
    since: i64,
    settings: MemorySettings,
}

impl Look<'_> {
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
            self.save(id, &row).await?;
            loaded = Some(said);
        }
        let Some((mark, said_at)) = row.mark else {
            return Ok(Went::Fine);
        };
        // The learning was stopped since: what waited then is not read behind the owner's back.
        if said_at < self.since {
            return Ok(Went::Fine);
        }
        let quiet = self.now - said_at;
        let rested = quiet >= i64::from(self.settings.rest_minutes) * 60_000;
        // A question to the owner is still open: he is not done, only away.
        if quiet < millis(SOON) || self.now < row.next_at || (state == "waiting" && !rested) {
            return Ok(Went::Fine);
        }
        if row.held.is_none() {
            let said = match loaded {
                Some(said) => said,
                None => self.said(id, row.settled_seq, last).await?,
            };
            let Some(held) = self.read(&said, &mut row).await? else {
                self.save(id, &row).await?;
                return Ok(Went::Failed);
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
            row.held = Some(held);
            self.save(id, &row).await?;
        }
        let ready = row.held.as_ref().is_some_and(|held| held.done || rested);
        if ready && let Some(held) = row.held.take() {
            let mut lessons = held.lessons;
            lessons.truncate(reading::MAX_LESSONS.saturating_sub(row.kept) as usize);
            row.kept += PersonaMemory::new(Arc::clone(self.core))
                .learn(self.persona, id.to_string(), lessons)
                .await
                .map_err(|error| error.to_string())?;
            row.settled_seq = mark;
            row.mark = None;
            self.save(id, &row).await?;
            // Deleted meanwhile: its words must not stay behind it.
            if !self.service.history().exists(id).await? {
                PersonaMemory::new(Arc::clone(self.core))
                    .conversation_deleted(id.to_string())
                    .await
                    .map_err(|error| error.to_string())?;
            }
        }
        Ok(Went::Fine)
    }

    /// One reading of `said`; `None` when it failed, `row` then saying when to try again, or
    /// that these messages are given up.
    async fn read(&self, said: &[Said], row: &mut Row) -> Result<Option<Held>, String> {
        let most = reading::MAX_LESSONS.saturating_sub(row.kept);
        if most == 0 {
            return Ok(Some(Held {
                done: true,
                lessons: Vec::new(),
            }));
        }
        let (known, forgotten) = PersonaMemory::new(Arc::clone(self.core))
            .before_reading(self.persona)
            .await
            .map_err(|error| error.to_string())?;
        let answer = model::ask(
            self.core,
            self.persona,
            reading::instructions(most),
            reading::input(said, &known, &forgotten),
        )
        .await;
        let now = self.now;
        if !answer.model.is_empty() {
            let (model, tokens) = (answer.model, answer.tokens);
            ledger(self.core, move |ledger| ledger.count(now, &model, tokens)).await?;
        }
        let read = answer
            .text
            .and_then(|text| reading::accept(&text, said, &known).ok_or(model::Fault::Malformed));
        match read {
            Ok(read) => {
                ledger(self.core, Ledger::recovered).await?;
                Ok(Some(Held {
                    done: read.done,
                    lessons: read.lessons,
                }))
            }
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
                Ok(None)
            }
        }
    }
}
