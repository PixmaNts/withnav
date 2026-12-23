//! Extensions in the host: their data, their calls and their drafts.
//!
//! The engine keeps what the owner approved ([`assistant_engine::extensions`]); here is what runs.
//! `data/extensions/<id>/` holds one extension's data: `data.sqlite`, `copies/` (the data before
//! each change of version) and `shown.json` (the last display of each view).
//! `data/extension-drafts/<id>/` holds what is being written: the files, the data of its trials
//! and, while a card waits, that data as the card showed it.
//!
//! An approval never writes on the owner's data in place: the next data file is made beside it, on
//! a copy, and takes its place once the engine has recorded the answer. A stop in between is
//! finished at the next opening ([`Extensions::settle`]).

mod approval;
mod call;
mod check;
mod data;
mod drafts;
mod folder;
mod given;
mod proposal;
mod reach;
mod reads;
mod real;
mod tools;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::Duration;

use assistant_api::extension::{
    ExtensionCard, ExtensionDetail, ExtensionItem, FileChange, ToolItem, ViewItem, ViewShown,
};
use assistant_core::extension::{
    self as rules, Files, Kind, Manifest, PROGRAM, Place, SCHEMA, arguments,
};
use assistant_engine::Engine;
use assistant_engine::extensions::{APPROVE_ERASE, APPROVE_TRIED, ActiveExtension};
use assistant_engine::ports::extensions::{Approval, ExtensionHost, Prepared, PreparedFuture};
use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::{OwnedMutexGuard, OwnedRwLockWriteGuard, RwLock};

use crate::AssistantDirs;
use crate::persona_host::{HostCore, PersonaHost};
pub(crate) use approval::Port;
use call::{Call, Done, run};
use data::{Data, Moment, copy, erase, replace};
pub use folder::{check_folder, propose_folder};
use real::{Real, Tools};
pub(crate) use tools::{OWNER_ASKED, TOOLS, install};

/// The largest file an owner gives: five years of a bank's statements as CSV.
pub(crate) const MAX_GIVEN: usize = 3 << 20;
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
    /// One call that writes at a time.
    write: Arc<tokio::sync::Mutex<()>>,
    /// Held shared by every call, alone by an approval that replaces the file.
    file: Arc<RwLock<()>>,
}

pub struct Extensions {
    dirs: AssistantDirs,
    engine: Engine,
    worker: Result<PathBuf, String>,
    host: OnceLock<Weak<HostCore>>,
    locks: Mutex<HashMap<String, Locks>>,
    /// Files dropped on a page, until the call that reads them ends.
    given: Mutex<Vec<(String, Value)>>,
}

impl std::fmt::Debug for Extensions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Extensions").finish_non_exhaustive()
    }
}

/// What a tool of an extension answered.
#[derive(Debug, PartialEq)]
pub enum Pressed {
    Said(String),
    Shown(Box<assistant_api::display::Display>),
}

/// One version ready to run.
#[derive(Clone)]
struct Running {
    id: String,
    version: i64,
    files: Files,
    manifest: Manifest,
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
            given: Mutex::default(),
        }
    }

    pub(crate) fn attach(&self, host: &Arc<HostCore>) {
        let _ = self.host.set(Arc::downgrade(host));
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
        self.running(id)
    }

    /// Finishes what a stop left between the engine's record of an approval and the data taking
    /// its place, then forgets the files of approvals that never were. The caller holds the file.
    fn settle(&self, running: &Running) -> Result<(), String> {
        let (id, version) = (running.id.as_str(), running.version);
        let next = self.next(id, version);
        if next.exists() {
            let kept = self.kept(id, version)?;
            replace(&next, &self.data(id), Some(&kept)).map_err(|error| error.to_string())?;
            let _ = fs::remove_file(self.dir(id).join("shown.json"));
        }
        for entry in fs::read_dir(self.dir(id)).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with("next-") {
                let _ = fs::remove_file(entry.path());
            }
        }
        Ok(())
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
        let opened = self.settle(&running).and_then(|()| {
            crate::dirs::create_private(&self.dir(id)).map_err(|error| error.to_string())?;
            Data::open(&self.data(id))?.applied()
        });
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

    /// Looks at every extension in service, once at the start of Bosco: a broken one is suspended
    /// with its reason, and never stops the start. The tests run again only after an update.
    pub async fn start(self: Arc<Self>) {
        drafts::forget_checks(&self.dirs);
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
        let _file = self.locks(id).file.write_owned().await;
        let (this, name) = (Arc::clone(self), id.to_owned());
        let faults = tokio::task::spawn_blocking(move || this.faults(&name, tests))
            .await
            .unwrap_or_else(|_| Some("Sa vérification s’est arrêtée.".to_owned()));
        let marked = match &faults {
            Some(reason) => self.engine.suspend_extension(id, version, reason).await,
            None => self.engine.trust_extension(id, version, BUILD).await,
        };
        marked.map_err(|error| error.to_string())?;
        faults.map_or(Ok(()), Err)
    }

    /// The owner asks to look at a suspended extension again.
    pub async fn retry(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let version = self.running(id)?.version;
        self.look(id, version, true).await
    }

    // ---- calls

    /// One function on the real outside, off the runtime. `trial` holds what the owner agreed to
    /// for a draft; without it the version is one he approved.
    #[allow(clippy::too_many_arguments)]
    async fn real(
        self: &Arc<Self>,
        version: &Running,
        function: &str,
        args: Value,
        writes: Option<String>,
        path: PathBuf,
        trial: Option<drafts::Allowed>,
    ) -> Done {
        let failed = |why: String| Done {
            result: Err(why),
            trace: Vec::new(),
            refused: Vec::new(),
        };
        let worker = match self.worker() {
            Ok(worker) => worker.to_owned(),
            Err(why) => return failed(why),
        };
        let tools = if version.manifest.reach.read.is_empty() {
            Tools::new()
        } else {
            self.tools().await
        };
        let config = self.dirs.config_dir.clone();
        let approved = self
            .running(&version.id)
            .ok()
            .map(|running| running.manifest);
        let headers = real::headers(
            &version.manifest,
            |origin, secret| match &trial {
                None => true,
                Some(allowed) => {
                    allowed.secret(origin, secret)
                        || approved.as_ref().is_some_and(|manifest| {
                            let had = &manifest.reach.headers;
                            had.iter().any(|h| h.origin == origin && h.secret == secret)
                        })
                }
            },
            |name| crate::secrets::get(&config, name).map_err(|error| error.to_string()),
        );
        let home = trial.map(|allowed| {
            let mut home = allowed.origins();
            home.extend(
                approved
                    .into_iter()
                    .flat_map(|manifest| manifest.reach.fetch),
            );
            home
        });
        let mut world = Real {
            runtime: tokio::runtime::Handle::current(),
            tools,
            headers,
            approved: version.manifest.reach.fetch.clone(),
            trial: home,
        };
        let (version, function, now) = (version.clone(), function.to_owned(), self.now());
        let root = self.root();
        let done = tokio::task::spawn_blocking(move || {
            let call = Call {
                worker: &worker,
                manifest: &version.manifest,
                source: version.files.get(PROGRAM).map_or("", String::as_str),
                function: &function,
                args,
                now: &now,
                writes: writes.as_deref(),
                root,
            };
            run(&call, &path, &mut world)
        });
        done.await
            .unwrap_or_else(|_| failed("the call stopped".to_owned()))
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
        let locks = self.locks(id);
        let _file = locks.file.read_owned().await;
        let version = self.serving(id)?;
        let view = version
            .manifest
            .view(name)
            .ok_or_else(|| format!("elle n’a pas de vue « {name} »"))?;
        let args = arguments(&view.input, with).map_err(|faults| faults.join(" ; "))?;
        let stamp = json!([version.version, Data::open(&self.data(id))?.calls()]);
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
            let shown = done
                .result
                .and_then(|value| check::shown(&self.pictures(value), &version.manifest));
            let entry = match shown {
                Ok(display) => {
                    json!({"display": display, "at": self.now(), "read": read_at, "stamp": stamp, "error": null})
                }
                Err(why) => {
                    json!({"display": had["display"], "at": had["at"], "read": read_at, "stamp": stamp, "error": why})
                }
            };
            keep_shown(&path, &key, &entry);
            entry
        };
        Ok(ViewShown {
            version: u64::try_from(version.version).unwrap_or_default(),
            display: serde_json::from_value(entry["display"].clone()).unwrap_or_default(),
            at: entry["at"].as_str().map(str::to_owned),
            error: entry["error"].as_str().map(str::to_owned),
        })
    }

    /// What a button does. `call` names this press: the same one sent twice, after a reply that
    /// was lost, is done once.
    pub async fn press(
        self: &Arc<Self>,
        id: &str,
        name: &str,
        with: &Map<String, Value>,
        call: &str,
    ) -> Result<Pressed, String> {
        // In the order an approval takes them: the other way round, each would wait for the other.
        let locks = self.locks(id);
        let _write = locks.write.lock_owned().await;
        let _file = locks.file.read_owned().await;
        let version = self.serving(id)?;
        let tool = version
            .manifest
            .tool(name)
            .ok_or_else(|| format!("elle n’a pas d’action « {name} »"))?;
        let with = self.given_files(&tool.input, with)?;
        let args = arguments(&tool.input, &with).map_err(|faults| faults.join(" ; "))?;
        let id_of_call = Some(format!("press:{call}"));
        let done = self
            .real(&version, name, args, id_of_call, self.data(id), None)
            .await;
        said(self, done.result?, &version.manifest)
    }
}

/// Where every extension's data is.
pub(crate) fn root(dirs: &AssistantDirs) -> PathBuf {
    dirs.data_dir.join("extensions")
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
    if all.as_object().is_some_and(|all| all.len() > 60) {
        all = json!({});
    }
    all[key] = entry.clone();
    let staged = path.with_extension("new");
    let kept = fs::write(&staged, all.to_string()).and_then(|()| fs::rename(&staged, path));
    if let Err(error) = kept {
        tracing::warn!(%error, "the display of an extension was not kept");
    }
}

/// What a tool returned: a display, or a sentence.
fn said(extensions: &Extensions, value: Value, manifest: &Manifest) -> Result<Pressed, String> {
    Ok(match value {
        Value::Null => Pressed::Said(String::new()),
        Value::String(text) => Pressed::Said(assistant_core::display::dated(&text)),
        value if value.is_object() => match check::shown(&extensions.pictures(value), manifest)? {
            Some(display) => Pressed::Shown(Box::new(display)),
            None => Pressed::Said(String::new()),
        },
        other => Pressed::Said(other.to_string()),
    })
}

#[cfg(test)]
mod tests;
