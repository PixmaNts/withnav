//! Extensions in the host: their data, their calls and their drafts.
//!
//! The engine keeps what the owner approved ([`assistant_engine::extensions`]); here is what runs.
//! `data/extensions/<id>/` holds one extension's data: `data.sqlite`, `copies/` (the data before
//! each change of version) and `shown.json` (the last display of each view).
//! `data/extension-drafts/<id>/` holds what is being written: the files, the data of its trials
//! and, while a card waits, that data as the card showed it.
//!
//! An approval never writes on the owner's data in place: the next data file is made beside it, on
//! a copy, and takes its place once the engine has recorded the answer. What is to be done with the
//! files is written down before the engine answers ([`approval::Unfinished`]): a stop in between is
//! finished at the next start, and nothing runs on that extension until then.

mod acting;
mod approval;
mod aside;
mod call;
mod changes;
mod check;
mod data;
mod drafts;
mod files;
mod folder;
mod given;
mod handover;
mod meetings;
mod news;
mod page;
mod press;
mod proposal;
mod reach;
mod reads;
mod real;
mod sending;
mod story;
mod tools;
mod total;
mod veil;
mod workflows;

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::Duration;

use assistant_api::extension::SendSecret;
use assistant_api::extension::{
    ExtensionCard, ExtensionDetail, ExtensionItem, FileChange, ToolItem, ViewItem, ViewShown,
};
use assistant_core::extension::{
    self as rules, Files, Kind, Manifest, PROGRAM, Place, SCHEMA, Tools as Pins, arguments,
};
use assistant_engine::Engine;
use assistant_engine::extensions::{APPROVE_ERASE, APPROVE_TRIED, ActiveExtension};
use assistant_engine::ports::agents::PersonaAgents;
use assistant_engine::ports::extensions::{Approval, ExtensionHost, Prepared, PreparedFuture};
use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::{OwnedMutexGuard, OwnedRwLockWriteGuard, RwLock};

use crate::AssistantDirs;
use crate::persona_host::{HostCore, PersonaHost};
pub(crate) use acting::target_words;
use acting::{Act, Questions};
pub(crate) use approval::Port;
use call::{Call, Done, Writes, run};
use data::Data;
pub(crate) use files::copy as copy_data;
use files::{Moment, copy, digest, erase, replace};
pub use folder::{check_folder, propose_folder};
use given::From;
pub(crate) use given::received;
pub(crate) use handover::COPIES as HANDOVER;
use handover::Held;
pub use meetings::Outcome;
pub(crate) use page::POLICY as PAGE_POLICY;
pub use press::{Agree, Pressed};
use real::{Grants, Real, Tools};
pub(crate) use tools::{OWNER_ASKED, TOOLS, install};
pub(crate) use workflows::Refused;

/// The largest file an owner gives: five years of a bank's statements as CSV.
pub(crate) const MAX_GIVEN: usize = 3 << 20;
/// The largest file that is no text: only a tool reads it, and it travels to it whole.
pub(crate) const MAX_BINARY: usize = 10_000_000;
/// How long a page waits for what a drop left, before it is dropped again.
const GIVEN: usize = 20;
/// The copies of the data kept, newest last.
const COPIES: usize = 5;
/// The build whose tests passed is remembered by this name.
const BUILD: &str = env!("CARGO_PKG_VERSION");

fn token() -> String {
    ulid::Ulid::generate().to_string().to_lowercase()
}

#[derive(Clone, Default)]
struct Locks {
    /// One thing at a time on the draft: writing it, trying it, putting it on a card.
    draft: Arc<tokio::sync::Mutex<()>>,
    /// One call that writes at a time.
    write: Arc<tokio::sync::Mutex<()>>,
    /// Held shared by every call, alone by an approval that replaces the file.
    file: Arc<RwLock<()>>,
    /// One reading for the badges at a time: devices asking together share it.
    news: Arc<tokio::sync::Mutex<()>>,
}

tokio::task_local! {
    /// The guards of the operation under way, for the blocking work it starts.
    static HELD: Vec<Arc<dyn Any + Send + Sync>>;
}

/// Does `work` under `guard`, and under what is held already.
async fn holding<F: Future>(guard: impl Any + Send + Sync, work: F) -> F::Output {
    let mut held = HELD.try_with(Clone::clone).unwrap_or_default();
    held.push(Arc::new(guard));
    HELD.scope(held, work).await
}

/// Blocking work of an extension. It goes on when whoever awaits it is cancelled, so it owns what
/// is held until it ends: released with the caller, a second proposal saw a trial not yet written,
/// and a late write could race an activation (2026-12-23).
fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> tokio::task::JoinHandle<T> {
    let held = HELD.try_with(Clone::clone).unwrap_or_default();
    tokio::task::spawn_blocking(move || {
        let _held = held;
        work()
    })
}

pub struct Extensions {
    dirs: AssistantDirs,
    engine: Engine,
    worker: Result<PathBuf, String>,
    host: OnceLock<Weak<HostCore>>,
    locks: Mutex<HashMap<String, Locks>>,
    /// What buttons want to send, until the owner answers.
    questions: Questions,
    /// Pages of extensions waiting for their one load.
    pages: page::Pages,
    /// Files dropped on a page, until a call reads them.
    given: Mutex<Vec<(String, given::Given)>>,
    /// The Coordinator's folder, where the owner's attachments are.
    folder: OnceLock<PathBuf>,
    /// The one bounded request to a persona's model a rendez-vous makes.
    agents: OnceLock<Arc<dyn PersonaAgents>>,
    /// The rendez-vous under way, by extension and name: two runs of one never overlap.
    running_meetings: Mutex<HashSet<(String, String)>>,
    /// Why a launched run stopped, for the page: until the next run, a removal or a restart.
    launch_troubles: Mutex<HashMap<(String, String), String>>,
    #[cfg(test)]
    dies: Mutex<Option<meetings::Dies>>,
    #[cfg(test)]
    budget: Mutex<Option<(Duration, Duration)>>,
}

impl std::fmt::Debug for Extensions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Extensions").finish_non_exhaustive()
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
    fn schema(&self) -> &str {
        self.files.get(SCHEMA).map_or("", String::as_str)
    }
}

/// Every reason shown to the owner names the extension by itself: it stands beside its title.
fn unreadable(faults: &[String]) -> String {
    format!(
        "Cette version de Bosco ne sait plus la lire : {}",
        faults.first().map_or("", String::as_str)
    )
}

impl Extensions {
    pub fn new(dirs: &AssistantDirs, engine: Engine, worker: Result<PathBuf, String>) -> Self {
        Self {
            dirs: dirs.clone(),
            engine,
            worker,
            host: OnceLock::new(),
            locks: Mutex::default(),
            questions: Questions::default(),
            pages: page::Pages::default(),
            given: Mutex::default(),
            folder: OnceLock::new(),
            agents: OnceLock::new(),
            running_meetings: Mutex::default(),
            launch_troubles: Mutex::default(),
            #[cfg(test)]
            dies: Mutex::default(),
            #[cfg(test)]
            budget: Mutex::default(),
        }
    }

    pub(crate) fn attach(&self, host: &Arc<HostCore>) {
        let _ = self.host.set(Arc::downgrade(host));
        self.set_agents(crate::persona_agents::HostAgents::new(host));
        if let Some(folder) = host.own_folder(&crate::personas::Persona::Coordinator) {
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

    /// Where every extension's data is; made when the first one needs it.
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

    /// Where the data of a removed extension goes when the owner keeps it.
    fn aside(&self) -> PathBuf {
        aside(&self.dirs)
    }

    fn next(&self, id: &str, version: i64) -> PathBuf {
        self.dir(id).join(format!("next-{version}.sqlite"))
    }

    fn locks(&self, id: &str) -> Locks {
        let mut all = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
        all.entry(id.to_owned()).or_default().clone()
    }

    /// The present instant in the owner's zone, as `now()` gives it.
    fn now(&self) -> String {
        let (_, zone) = self.engine.owner_zone();
        let now = OffsetDateTime::from(std::time::SystemTime::UNIX_EPOCH)
            + Duration::from_millis(
                u64::try_from(self.engine.current_time_ms()).unwrap_or_default(),
            );
        let now = now.replace_nanosecond(0).unwrap_or(now);
        assistant_core::time::zone::to_local(now, zone)
            .unwrap_or(now)
            .format(&Rfc3339)
            .unwrap_or_default()
    }

    // ---- what is in service

    /// The version of `id` in service, whether or not it is suspended.
    fn running(&self, id: &str) -> Result<Running, String> {
        let active = self
            .engine
            .active_extension(id)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("il n’y a pas d’extension « {id} » en service"))?;
        readable(active)
    }

    /// The same, refused while it is suspended.
    fn serving(&self, id: &str) -> Result<Running, String> {
        let known = self
            .engine
            .known_extensions()
            .map_err(|error| error.to_string())?;
        if let Some(reason) = known
            .into_iter()
            .find(|known| known.id == id)
            .and_then(|known| known.reason)
        {
            return Err(format!("elle est suspendue. {reason}"));
        }
        self.settled(id)?;
        self.running(id)
    }

    /// The owner's data of `id`, once nothing is left to finish on it.
    fn live(&self, id: &str) -> Result<PathBuf, String> {
        self.settled(id)?;
        Ok(self.data(id))
    }

    /// Where the data in place goes when version `version` takes over.
    fn kept(&self, id: &str, version: i64) -> Result<PathBuf, String> {
        let copies = self.copies(id);
        crate::dirs::create_private(&copies).map_err(|error| error.to_string())?;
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
            .finish(id)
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
        let mut bench = check::Bench::new(&drafts::root(&self.dirs), self.worker()?)?;
        bench.zone = self.engine.owner_zone().1;
        Ok(bench)
    }

    /// Looks at every extension in service, once at the start of Bosco: a broken one is suspended
    /// with its reason, and never stops the start. The tests run again only after an update.
    pub async fn start(self: Arc<Self>) {
        drafts::forget_checks(&self.dirs);
        handover::forget_copies(&self.dirs.data_dir);
        for id in self.unfinished_ids() {
            if let Err(why) = self.catch_up(&id).await {
                tracing::error!(
                    id,
                    why,
                    "what the owner approved is not finished on the files"
                );
            }
        }
        let Ok(known) = self.engine.known_extensions() else {
            tracing::error!("the extensions could not be read at the start");
            return;
        };
        if known.iter().any(|known| known.version.is_some())
            && let Ok(worker) = self.worker()
        {
            match assistant_n1_worker::call::probe(worker) {
                Ok(held) if held.files && held.sockets && held.programs => {}
                held => tracing::warn!(
                    ?held,
                    "this kernel does not confine the process of an extension; only its interpreter does"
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
                tracing::warn!(id = known.id, why, "an extension is suspended");
            }
        }
    }

    /// Puts version `version` of `id` in service, or suspends it and says why.
    async fn look(self: &Arc<Self>, id: &str, version: i64, tests: bool) -> Result<(), String> {
        let file = self.locks(id).file.write_owned().await;
        holding(file, async {
            let (this, name) = (Arc::clone(self), id.to_owned());
            let faults = blocking(move || this.faults(&name, tests))
                .await
                .unwrap_or_else(|_| Some("Sa vérification s’est arrêtée.".to_owned()));
            let marked = match &faults {
                Some(reason) => self.engine.suspend_extension(id, version, reason).await,
                None => self.engine.trust_extension(id, version, BUILD).await,
            };
            marked.map_err(|error| error.to_string())?;
            faults.map_or(Ok(()), Err)
        })
        .await
    }

    /// The owner asks to look at a suspended extension again.
    pub async fn retry(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let version = self.running(id)?.version;
        self.look(id, version, true).await
    }

    // ---- calls

    /// One function on the real outside, off the runtime. `trial` is what Bosco knows of a draft's
    /// trials; without it the version is one he approved.
    async fn real(
        self: &Arc<Self>,
        version: &Running,
        function: &str,
        args: Value,
        writes: Option<Writes>,
        path: PathBuf,
        trial: Option<&drafts::Trial>,
    ) -> Done {
        let none = (writes, None, Vec::new());
        self.run_real(version, function, args, none, path, trial, None)
            .await
    }

    #[expect(clippy::too_many_arguments, reason = "one call and what surrounds it")]
    async fn run_real(
        self: &Arc<Self>,
        version: &Running,
        function: &str,
        args: Value,
        (writes, from, files): (Option<Writes>, Option<From>, Vec<Held>),
        path: PathBuf,
        trial: Option<&drafts::Trial>,
        press: Option<(Act, String)>,
    ) -> Done {
        let worker = match self.worker() {
            Ok(worker) => worker.to_owned(),
            Err(why) => return Done::failed(why),
        };
        let until = std::time::Instant::now() + call::PATIENCE;
        let tools = if version.manifest.reach.read.is_empty() {
            Tools::new()
        } else {
            // A server that never lists its tools would hold the call, its guards and the turn of
            // a rendez-vous without end.
            match tokio::time::timeout_at(until.into(), self.tools()).await {
                Ok(tools) => tools,
                Err(_) => return Done::failed("the tools did not answer in time".to_owned()),
            }
        };
        let config = self.dirs.config_dir.clone();
        // A draft has beside its own trials what the version in service was approved with.
        let approved = match trial {
            None => Some(version.clone()),
            Some(_) => self.running(&version.id).ok(),
        };
        let had = approved
            .as_ref()
            .map(|running| running.manifest.reach.clone())
            .unwrap_or_default();
        // What leaves in a header, to be taken out of what comes back.
        let sealed = std::cell::RefCell::new(Vec::new());
        let headers = real::headers(
            &version.manifest,
            |origin, secret| {
                trial.is_none_or(|trial| {
                    trial.allowed.secret(origin, secret)
                        || had
                            .headers
                            .iter()
                            .any(|h| h.origin == origin && h.secret == secret)
                })
            },
            |name| {
                let value = crate::secrets::get(&config, name).map_err(|error| error.to_string());
                sealed.borrow_mut().extend(value.clone().ok().flatten());
                value
            },
        );
        let mut sealed = sealed.into_inner();
        for headers in headers.values().flatten() {
            sealed.extend(headers.iter().map(|(_, value)| value.clone()));
        }
        let mut secrets: std::collections::BTreeMap<String, Vec<SendSecret>> =
            std::collections::BTreeMap::new();
        for header in &version.manifest.reach.headers {
            let carried = SendSecret {
                header: header.name.clone(),
                secret: header.secret.clone(),
                before: header.before.clone(),
                after: header.after.clone(),
            };
            secrets
                .entry(header.origin.clone())
                .or_default()
                .push(carried);
        }
        let grants = Grants {
            origins: had.fetch,
            files: had.files,
            pins: approved.map(|running| running.tools).unwrap_or_default(),
            pressed: from == Some(From::Page),
            button: function.to_owned(),
            trial: trial.map(|trial| real::Trial {
                his: trial.his,
                home: trial.allowed.origins(),
                id: version.id.clone(),
                files: trial.files.clone(),
                acts: trial.acts.clone(),
            }),
        };
        // Only a tool can keep what it read: a view writes nothing.
        let keeps = trial.filter(|_| writes.is_some()).map(|_| real::Keeps {
            dirs: self.dirs.clone(),
            id: version.id.clone(),
            blank: path.ends_with(drafts::BLANK),
        });
        let (act, now) = match press {
            Some((act, now)) => (Some(act), now),
            None => (None, self.now()),
        };
        let mut world = Real {
            act,
            keeps,
            runtime: tokio::runtime::Handle::current(),
            tools,
            headers,
            secrets,
            veil: veil::Veil::new(sealed),
            reach: version.manifest.reach.fetch.clone(),
            grants,
            withheld: Vec::new(),
            private_read: false,
            private_elsewhere: false,
            files,
            data: self.dirs.data_dir.clone(),
            refused_file: None,
            host: self.core().ok().map(PersonaHost::from_core),
        };
        let (version, function) = (version.clone(), function.to_owned());
        let root = self.root();
        let done = blocking(move || {
            let call = Call {
                worker: &worker,
                manifest: &version.manifest,
                source: version.files.get(PROGRAM).map_or("", String::as_str),
                function: &function,
                args,
                now: &now,
                writes: writes.as_ref(),
                root,
                until,
            };
            let mut done = run(&call, &path, &mut world);
            // Bosco's sentence on a file, without the program's traceback around it.
            if let Some(why) = world.refused_file
                && done
                    .result
                    .as_ref()
                    .is_err_and(|error| error.contains(&why))
            {
                done.result = Err(why);
            }
            Done {
                withheld: world.withheld,
                asked: world.act.and_then(|act| act.asked),
                ..done
            }
        });
        done.await
            .unwrap_or_else(|_| Done::failed("the call stopped".to_owned()))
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

    /// One view as it is now. A view with a rhythm is read again when it is older than that, when
    /// the data changed or when he asks; the last good one stays, dated, when a reading fails.
    pub async fn view(
        self: &Arc<Self>,
        id: &str,
        name: &str,
        with: &Map<String, Value>,
        again: bool,
    ) -> Result<ViewShown, String> {
        self.catch_up(id).await?;
        let file = self.locks(id).file.read_owned().await;
        holding(file, async {
        let version = self.serving(id)?;
        let view = version
            .manifest
            .view(name)
            .ok_or_else(|| format!("elle n’a pas de vue « {name} »"))?;
        let args = arguments(&view.input, with).map_err(|faults| faults.join(" ; "))?;
        let data = Data::existing(&self.data(id))?;
        let (stamp, by_workflows) = (
            json!([version.version, data.calls()]),
            data.written_by_workflows(),
        );
        drop(data);
        let key = format!("{name} {args}");
        let path = self.dir(id).join("shown.json");
        let had = shown_before(&path)[&key].clone();
        let read_at = self.engine.current_time_ms() / 1000;
        let age = read_at - had["read"].as_i64().unwrap_or_default();
        let fresh = view.every.is_some_and(|every| (0..every).contains(&age))
            && had["stamp"] == stamp
            && had["error"].is_null();
        let entry = if fresh && !again {
            had
        } else {
            let data = self.data(id);
            let done = self.real(&version, name, args, None, data, None).await;
            let shown = done.result.and_then(|mut value| {
                let page = check::page_data(&mut value, Some(view))?;
                let value = self.pictures(value, &version.manifest.reach.fetch);
                Ok((check::shown(&value, &version.manifest)?, check::news(&value)?, page))
            });
            // Once it named something new, the bar reads it again for its badge.
            let named = had["news"] == true;
            let entry = match shown {
                Ok((display, new, page)) => {
                    let news = named || new.is_some();
                    json!({"display": display, "data": page, "new": new, "news": news, "at": self.now(), "read": read_at, "stamp": stamp, "workflows": by_workflows, "error": null})
                }
                Err(why) => {
                    json!({"display": had["display"], "data": had["data"], "new": had["new"], "news": named, "at": had["at"], "read": read_at, "stamp": stamp, "workflows": by_workflows, "error": why})
                }
            };
            keep_shown(&path, &key, &entry);
            entry
        };
        let install = Data::existing(&self.data(id))?.install()?;
        Ok(ViewShown {
            install: Some(install),
            version: u64::try_from(version.version).unwrap_or_default(),
            display: serde_json::from_value(entry["display"].clone()).unwrap_or_default(),
            at: entry["at"].as_str().map(str::to_owned),
            error: entry["error"].as_str().map(str::to_owned),
            new: serde_json::from_value(entry["new"].clone()).unwrap_or_default(),
            data: serde_json::from_value(entry["data"].clone()).unwrap_or_default(),
        })
        })
        .await
    }
}

/// Where every extension's data is.
pub(crate) fn root(dirs: &AssistantDirs) -> PathBuf {
    dirs.data_dir.join("extensions")
}

/// Beside the data of an extension: what waits in that file may not have been kept from Telegram.
/// Nothing of it is handed to Bosco while this is there.
const UNSURE: &str = "messages-held";

/// For a restored home: the source home may have sent since the backup what waits in the files of
/// the extensions. A file that cannot be reached now stays marked, and is tried again before
/// anything of it is handed over; a mark that cannot be written fails the settling of the restore.
pub(crate) fn keep_messages_from_telegram(dirs: &AssistantDirs) -> std::io::Result<()> {
    let all = match std::fs::read_dir(root(dirs)) {
        Ok(all) => all,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in all {
        let entry = entry?;
        // The lock of the backups is a file beside them.
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let folder = entry.path();
        // A folder that cannot be looked into is no proof that nothing waits there.
        if folder.join("data.sqlite").try_exists()? {
            std::fs::File::create(folder.join(UNSURE))?.sync_all()?;
            std::fs::File::open(&folder)?.sync_all()?;
            if let Err(why) = release(&folder) {
                tracing::warn!(why, "the restored messages of an extension are held");
            }
        }
    }
    Ok(())
}

/// Keeps what waits in the marked file of `folder` from Telegram, then takes the mark away.
fn release(folder: &Path) -> Result<(), String> {
    let marked = folder.join(UNSURE).try_exists();
    if !marked.map_err(|error| error.to_string())? {
        return Ok(());
    }
    data::Data::existing(&folder.join("data.sqlite"))?.keep_from_telegram()?;
    std::fs::remove_file(folder.join(UNSURE)).map_err(|error| error.to_string())
}

/// Where the data of a removed extension goes when the owner keeps it.
fn aside(dirs: &AssistantDirs) -> PathBuf {
    dirs.data_dir.join("extensions-removed")
}

/// Whether the database at `path` is one an extension wrote: it is then copied by [`copy_data`],
/// which keeps the identity of its rows.
pub(crate) fn owns(dirs: &AssistantDirs, path: &Path) -> bool {
    [root(dirs), aside(dirs), drafts::root(dirs)]
        .iter()
        .any(|folder| path.starts_with(folder))
}

/// Holds every extension still while a backup copies the engine's database and their files, so
/// that both tell of one moment. Without an extension there is nothing to hold.
pub(crate) fn hold(dirs: &AssistantDirs) -> anyhow::Result<impl Drop + use<>> {
    struct Held(#[expect(dead_code, reason = "held for its lock")] Option<Moment>);
    impl Drop for Held {
        fn drop(&mut self) {}
    }
    let root = root(dirs);
    if !root.is_dir() {
        return Ok(Held(None));
    }
    match Moment::alone(&root, Duration::from_secs(30))? {
        Some(moment) => Ok(Held(Some(moment))),
        None => anyhow::bail!(
            "an extension kept writing for 30 s: its data and Bosco's could not be copied at one moment; try again"
        ),
    }
}

fn readable(active: ActiveExtension) -> Result<Running, String> {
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

fn shown_before(path: &Path) -> Value {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_else(|| json!({}))
}

/// Keeps the last display of a view. Losing one costs a reading, so a failure is only logged.
fn keep_shown(path: &Path, key: &str, entry: &Value) {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = shown_before(path);
    if let Some(many) = all.as_object_mut().filter(|all| all.len() > 60) {
        // Which views name something new is not forgotten with the displays.
        many.retain(|_, entry| entry["news"] == true);
        if many.len() > 60 {
            many.clear();
        }
    }
    all[key] = entry.clone();
    let staged = path.with_extension("new");
    let kept = fs::write(&staged, all.to_string()).and_then(|()| fs::rename(&staged, path));
    if let Err(error) = kept {
        tracing::warn!(%error, "the display of an extension was not kept");
    }
}

#[cfg(test)]
mod tests;
