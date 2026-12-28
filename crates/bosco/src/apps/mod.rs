//! Apps in the host: their data, their calls and their drafts.
//!
//! The engine keeps what the owner approved ([`bosco_engine::apps`]); here is what runs.
//! `data/apps/<id>/` holds one app's data: `data.sqlite`, `copies/` (the data before
//! each change of version) and `shown.json` (the last display of each view).
//! `data/app-drafts/<id>/` holds what is being written: the files, the data of its trials
//! and, while a proposal waits, that data as the proposal showed it.
//!
//! An approval never writes on the owner's data in place: the next data file is made beside it, on
//! a copy, and takes its place once the engine has recorded the answer ([`approval`]).

mod acting;
mod approval;
mod aside;
mod call;
mod changes;
mod check;
mod data;
mod drafts;
mod files;
mod given;
mod handover;
mod page;
mod press;
mod proposal;
mod reach;
mod reads;
mod real;
mod sending;
mod shown;
mod story;
mod tools;
mod trial;
mod triggers;
mod veil;
mod workflows;

use bosco_core::time::instant;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
#[cfg(test)]
use std::time::Duration;

use bosco_core::api::app::{
    AppDetail, AppItem, FileChange, ShownApp, ToolItem, ViewItem, ViewShown,
};
use bosco_core::app::{
    self as rules, Files, Kind, Manifest, PROGRAM, Place, SCHEMA, Tools as Pins, arguments,
};
use bosco_engine::Engine;
use bosco_engine::apps::{APPROVE_TRIED, ActiveApp};
use bosco_engine::ports::agents::PersonaAgents;
use bosco_engine::ports::apps::{AppHost, Approval, Prepared, PreparedFuture};
use serde_json::{Map, Value, json};
use time::format_description::well_known::Rfc3339;
use tokio::sync::{OwnedMutexGuard, OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};

use crate::BoscoDirs;
use crate::persona_host::{HostCore, PersonaHost};
pub(crate) use acting::target_words;
pub(crate) use approval::Port;
use call::{Call, Done, World};
use data::Data;
pub(crate) use files::copy as copy_data;
use files::{copy, erase, replace};
pub(crate) use given::{Giver, received};
pub(crate) use handover::COPIES as HANDOVER;
pub(crate) use page::POLICY as PAGE_POLICY;
pub use press::Pressed;
pub use reads::Kept;
use real::{Real, Tools};
pub use tools::OWNER_ASKED;
pub(crate) use tools::{TOOLS, allow_work, install};
pub(crate) use workflows::Refused;

/// The largest file an owner gives: five years of a bank's statements as CSV.
pub(crate) const MAX_GIVEN: usize = 3_000_000;
/// The largest file that is no text: only a tool reads it, and it travels to it whole.
pub(crate) const MAX_BINARY: usize = 10_000_000;
/// How long a page waits for what a drop left, before it is dropped again.
const GIVEN: usize = 20;
/// The copies of the data kept, newest last.
const COPIES: usize = 5;
/// The build whose tests passed is remembered by this name.
const BUILD: &str = env!("CARGO_PKG_VERSION");

/// An error as the sentence it gives.
fn why(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// The lock, whatever a panic left of it: what these hold stays whole.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn token() -> String {
    ulid::Ulid::generate().to_string().to_lowercase()
}

/// `text` cut to `most` characters, an ellipsis marking the cut.
fn shorter(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    text.chars().take(most).chain(['…']).collect()
}

#[derive(Clone, Default)]
struct Locks {
    /// One thing at a time on the draft: writing it, trying it, putting it on a proposal.
    draft: Arc<tokio::sync::Mutex<()>>,
    /// One call that writes at a time.
    write: Arc<tokio::sync::Mutex<()>>,
    /// Held shared by every call, alone by an approval that replaces the file.
    file: Arc<RwLock<()>>,
    /// One reading for the badges at a time: devices asking together share it.
    news: Arc<tokio::sync::Mutex<()>>,
}

/// The draft, held until whatever reads or writes its trials has ended.
type Draft = Arc<OwnedMutexGuard<()>>;

/// What a call holds while it runs: the data shared, and for one that writes the only write.
type Locked = (Option<OwnedMutexGuard<()>>, OwnedRwLockReadGuard<()>);

/// Blocking work of an app; it stops with a panic only. It goes on when whoever awaits it is cancelled (a stopped turn, a
/// closed page), so it keeps `held`, the locks it works under, until it ends: released with the
/// caller, a second proposal saw a trial not yet written, and a late write could race an activation
/// (2026-12-23).
async fn blocking<T: Send + 'static>(
    held: impl Send + 'static,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let done = tokio::task::spawn_blocking(move || {
        let _held = held;
        work()
    });
    done.await
        .unwrap_or_else(|_| Err("Bosco s’est arrêté pendant ce travail.".to_owned()))
}

pub struct Apps {
    dirs: BoscoDirs,
    engine: Engine,
    worker: Result<PathBuf, String>,
    host: OnceLock<Weak<HostCore>>,
    locks: Mutex<HashMap<String, Locks>>,
    /// The files that are no text of the sends he is asked about, by question.
    waiting_files: Mutex<HashMap<String, Vec<handover::Held>>>,
    /// Pages of apps waiting for their one load.
    pages: page::Pages,
    /// Files dropped on a page, until a call reads them.
    given: Mutex<Vec<(String, given::Given)>>,
    /// Bosco's folder, where the owner's attachments are.
    folder: OnceLock<PathBuf>,
    /// The one bounded request to a persona's model a trigger makes.
    agents: OnceLock<Arc<dyn PersonaAgents>>,
    /// The triggers under way, by app and name: two runs of one never overlap.
    running_triggers: Mutex<HashSet<(String, String)>>,
    #[cfg(test)]
    budget: Mutex<Option<(Duration, Duration)>>,
}

impl std::fmt::Debug for Apps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Apps").finish_non_exhaustive()
    }
}

/// One version ready to run.
#[derive(Clone)]
struct Running {
    id: String,
    version: i64,
    files: Files,
    manifest: Manifest,
    /// Its MCP tools as they were approved; none for a draft.
    tools: Pins,
}

impl Running {
    /// Files nobody approved yet: no tool is pinned to them.
    fn unapproved(id: &str, files: Files, manifest: Manifest) -> Self {
        Self {
            id: id.to_owned(),
            version: 0,
            files,
            manifest,
            tools: Pins::new(),
        }
    }

    fn schema(&self) -> &str {
        self.files.get(SCHEMA).map_or("", String::as_str)
    }
}

/// Every reason shown to the owner names the app by itself: it stands beside its title.
fn unreadable(faults: &[String]) -> String {
    format!(
        "Cette version de Bosco ne sait plus la lire : {}",
        faults.first().map_or("", String::as_str)
    )
}

impl Apps {
    pub fn new(dirs: &BoscoDirs, engine: Engine, worker: Result<PathBuf, String>) -> Self {
        Self {
            dirs: dirs.clone(),
            engine,
            worker,
            host: OnceLock::new(),
            locks: Mutex::default(),
            waiting_files: Mutex::default(),
            pages: page::Pages::default(),
            given: Mutex::default(),
            folder: OnceLock::new(),
            agents: OnceLock::new(),
            running_triggers: Mutex::default(),
            #[cfg(test)]
            budget: Mutex::default(),
        }
    }

    pub(crate) fn attach(&self, host: &Arc<HostCore>) {
        let _ = self.host.set(Arc::downgrade(host));
        self.set_agents(crate::persona_agents::HostAgents::new(host));
        if let Some(folder) = host.own_folder(&crate::personas::Persona::Bosco) {
            let _ = self.folder.set(folder.path);
        }
    }

    fn core(&self) -> Result<Arc<HostCore>, String> {
        let core = self.host.get().and_then(Weak::upgrade);
        core.ok_or_else(|| "Bosco s’arrête".to_owned())
    }

    fn worker(&self) -> Result<&Path, String> {
        self.worker.as_deref().map_err(Clone::clone)
    }

    /// Where every app's data is; made when the first one needs it.
    fn root(&self) -> PathBuf {
        root(&self.dirs)
    }

    fn dir(&self, id: &str) -> PathBuf {
        self.root().join(id)
    }

    fn data(&self, id: &str) -> PathBuf {
        self.dir(id).join("data.sqlite")
    }

    fn copies(&self, id: &str) -> PathBuf {
        self.dir(id).join("copies")
    }

    /// Where the data of a removed app goes when the owner keeps it.
    fn aside(&self) -> PathBuf {
        aside(&self.dirs)
    }

    fn next(&self, id: &str, version: i64) -> PathBuf {
        self.dir(id).join(format!("next-{version}.sqlite"))
    }

    fn locks(&self, id: &str) -> Locks {
        let mut all = lock(&self.locks);
        all.entry(id.to_owned()).or_default().clone()
    }

    /// The instant `ms` in the owner's zone, to the second.
    fn instant(&self, ms: i64) -> String {
        let (_, zone) = self.engine.owner_zone();
        let Some(at) = instant::from_ms(ms) else {
            return String::new();
        };
        let at = at.replace_nanosecond(0).unwrap_or(at);
        bosco_core::time::zone::to_local(at, zone)
            .unwrap_or(at)
            .format(&Rfc3339)
            .unwrap_or_default()
    }

    /// The present instant, as `now()` gives it to a program.
    fn now(&self) -> String {
        self.instant(self.engine.current_time_ms())
    }

    // ---- what is in service

    /// The version of `id` in service, whether or not it is suspended.
    fn running(&self, id: &str) -> Result<Running, String> {
        let active = self
            .engine
            .active_app(id)
            .map_err(why)?
            .ok_or_else(|| format!("il n’y a pas d’app « {id} » en service"))?;
        readable(active)
    }

    /// The same, refused while it is suspended.
    fn serving(&self, id: &str) -> Result<Running, String> {
        let known = self.engine.known_apps().map_err(why)?;
        if let Some(reason) = known
            .into_iter()
            .find(|known| known.id == id)
            .and_then(|known| known.reason)
        {
            return Err(format!("elle est suspendue. {reason}"));
        }
        self.running(id)
    }

    /// Where the data in place goes when version `version` takes over.
    fn kept(&self, id: &str, version: i64) -> Result<PathBuf, String> {
        let copies = self.copies(id);
        crate::dirs::create_private(&copies).map_err(why)?;
        let mut names = copies_in(&copies);
        while names.len() >= COPIES {
            erase(&copies.join(names.remove(0)));
        }
        let day = self.now();
        Ok(copies.join(format!(
            "{}-avant-version-{version}.sqlite",
            day[..19].replace(':', "h")
        )))
    }

    /// Why the version in service cannot run as it is. Blocking.
    fn faults(&self, id: &str, tests: bool) -> Option<String> {
        let running = match self.running(id) {
            Ok(running) => running,
            Err(why) => return Some(why),
        };
        let opened = self
            .put_in_place(id, running.version)
            .and_then(|()| Data::existing(&self.data(id))?.applied());
        let had = match opened {
            Ok(had) => had,
            Err(why) => return Some(format!("Ses données ne s’ouvrent pas : {why}")),
        };
        if rules::steps(running.schema()).as_ref() != Ok(&had) {
            return Some(
                "La forme de ses données n’est pas celle que cette version attend.".to_owned(),
            );
        }
        if !tests {
            return None;
        }
        let checked = self
            .bench()
            .map(|bench| check::check(&bench, id, &running.files, Some(&self.data(id))));
        match checked {
            Ok(checked) if checked.faults.is_empty() => None,
            Ok(checked) => Some(format!(
                "Ses vérifications ne passent plus avec Bosco {BUILD} : {}",
                check::cut(&checked.faults[0], 400)
            )),
            Err(why) => Some(why),
        }
    }

    fn bench(&self) -> Result<check::Bench, String> {
        check::Bench::new(&drafts::root(&self.dirs), self.worker()?)
    }

    /// Looks at every app in service, once at the start of Bosco: a broken one is suspended
    /// with its reason, and never stops the start. The tests run again only after an update.
    pub async fn start(self: Arc<Self>) {
        drafts::forget_checks(&self.dirs);
        handover::forget_copies(&self.dirs.data_dir);
        let (Ok(known), Ok(removed)) = (self.engine.known_apps(), self.engine.removed_apps())
        else {
            tracing::error!("the apps could not be read at the start");
            return;
        };
        // A stop right after he accepted a removal left its data in place.
        for (id, erased) in removed {
            if self.data(&id).exists()
                && let Err(why) = self.put_away(&id, erased)
            {
                tracing::warn!(id, why, "the data of a removed app stays where it was");
            }
        }
        if known.iter().any(|known| known.version.is_some())
            && let Ok(worker) = self.worker()
        {
            match bosco_n1_worker::call::probe(worker) {
                Ok(held) if held.files && held.sockets && held.programs => {}
                held => tracing::warn!(
                    ?held,
                    "this kernel does not confine the process of an app; only its interpreter does"
                ),
            }
        }
        for known in known {
            let Some(version) = known.version else {
                continue;
            };
            let again = known.checked_with.as_deref() != Some(BUILD);
            if let Err(why) = self
                .look(&known.id, version, again || known.suspended)
                .await
            {
                tracing::warn!(id = known.id, why, "an app is suspended");
            }
        }
    }

    /// Puts version `version` of `id` in service, or suspends it and says why.
    async fn look(self: &Arc<Self>, id: &str, version: i64, tests: bool) -> Result<(), String> {
        let file = Arc::new(self.alone(id).await);
        let (this, name) = (Arc::clone(self), id.to_owned());
        let faults = blocking(Arc::clone(&file), move || Ok(this.faults(&name, tests)))
            .await
            .unwrap_or_else(Some);
        let marked = match &faults {
            Some(reason) => self.engine.suspend_app(id, version, reason).await,
            None => self.engine.trust_app(id, version, BUILD).await,
        };
        marked.map_err(why)?;
        faults.map_or(Ok(()), Err)
    }

    /// The owner asks to look at a suspended app again.
    pub async fn retry(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let version = self.running(id)?.version;
        self.look(id, version, true).await
    }

    // ---- locks, always taken in this order: draft, write, file. The other way round, two would
    // wait for each other.

    /// One thing at a time on the draft of `id`.
    async fn drafting(&self, id: &str) -> Draft {
        Arc::new(self.locks(id).draft.lock_owned().await)
    }

    /// A call that only reads the data of `id`.
    async fn reading(&self, id: &str) -> Locked {
        (None, self.locks(id).file.read_owned().await)
    }

    /// A call that writes it: one at a time.
    async fn writing(&self, id: &str) -> Locked {
        let write = self.locks(id).write.lock_owned().await;
        (Some(write), self.reading(id).await.1)
    }

    /// No call at all: what replaces or removes the data.
    async fn alone(&self, id: &str) -> (OwnedMutexGuard<()>, OwnedRwLockWriteGuard<()>) {
        let locks = self.locks(id);
        let write = locks.write.lock_owned().await;
        (write, locks.file.write_owned().await)
    }

    // ---- calls

    /// Runs `call` on the data at `data` with `world` answering for the outside, or says why there
    /// is none. Every call on an app's data passes here: off the runtime, and `held`, the locks it
    /// works under, kept until it ends.
    async fn run<W: World + Send + 'static>(
        &self,
        call: Call,
        data: PathBuf,
        world: Result<W, String>,
        held: impl Send + 'static,
    ) -> Done {
        let ready = self
            .worker()
            .and_then(|worker| Ok((worker.to_owned(), world?)));
        let (worker, mut world) = match ready {
            Ok(ready) => ready,
            Err(why) => return Done::failed(why),
        };
        let place = tokio::time::timeout_at(call.until.into(), call::PLACES.acquire());
        let Ok(Ok(place)) = place.await else {
            return Done::failed("trop d’apps travaillent en même temps ; recommencez".to_owned());
        };
        blocking((held, place), move || {
            Ok(call.run(&worker, &data, &mut world))
        })
        .await
        .unwrap_or_else(Done::failed)
    }

    /// The tools of the declared MCP servers that answer now.
    async fn tools(&self) -> Tools {
        let Ok(core) = self.core() else {
            return Tools::new();
        };
        PersonaHost::from_core(Arc::clone(&core))
            .editor()
            .offers()
            .await;
        let catalog = core.catalog.lock().await;
        let tools = catalog.as_ref().map(crate::persona_editor::Catalog::tools);
        tools
            .unwrap_or_default()
            .into_iter()
            .filter_map(|tool| {
                let (server, name) = tool.described().map(|(s, n, _)| (s, n))?;
                Some((format!("{server}__{name}"), tool.clone()))
            })
            .collect()
    }
}

/// Where every app's data is.
pub(crate) fn root(dirs: &BoscoDirs) -> PathBuf {
    dirs.data_dir.join("apps")
}

/// Where the data of a removed app goes when the owner keeps it.
fn aside(dirs: &BoscoDirs) -> PathBuf {
    dirs.data_dir.join("apps-removed")
}

/// Whether the database at `path` is one an app wrote: it is then copied by [`copy_data`],
/// which keeps the identity of its rows.
pub(crate) fn owns(dirs: &BoscoDirs, path: &Path) -> bool {
    [root(dirs), aside(dirs), drafts::root(dirs)]
        .iter()
        .any(|folder| path.starts_with(folder))
}

fn readable(active: ActiveApp) -> Result<Running, String> {
    if active.files.is_empty() {
        return Err("Ses fichiers ne sont plus ceux que vous avez approuvés.".to_owned());
    }
    let manifest = rules::read(&active.id, &active.files).map_err(|faults| unreadable(&faults))?;
    Ok(Running {
        id: active.id,
        version: active.version,
        files: active.files,
        manifest,
        tools: active.tools,
    })
}

/// The kept copies' names, oldest first: a name starts with its date.
fn copies_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.ends_with(".sqlite"))
        .collect();
    names.sort();
    names
}

#[cfg(test)]
mod tests;
