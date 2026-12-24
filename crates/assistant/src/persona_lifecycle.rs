//! Pausing a persona, and deleting one with everything it holds.
//!
//! A pause is the engine's ([`assistant_engine::Engine::pause_persona`]); the channels the owner
//! writes through refuse a new message with [`PAUSED`].
//!
//! A deletion, when the owner confirms it ([`request`]): a marker file
//! (`<personas_dir>/<id>.deleted`) is written, the persona leaves the definitions in effect, the
//! engine gives its open tasks to the owner, revokes its rights and records the deletion, all in
//! one transaction, and its definition is moved aside (`<id>.md.deleted`), where no release looks
//! for one. Its service is then closed and its conversations, remembered facts, permission rules,
//! own folder, skills and model assignment are erased, its definition last. No start serves a
//! persona that has a marker ([`crate::personas::Roster::load`]); a deletion cut short is
//! finished by the next one ([`finish_deletions`]), before any persona is served.
//!
//! A marker alone erases nothing: it may have been forged, or come with a backup. The engine must
//! hold the record of that very deletion ([`record`]), made in this copy of `engine.db`. A marker
//! without it is reported, and the owner keeps the persona ([`dismiss`]) or deletes it anew.
//!
//! Every step of the erasing may be done again: a start cut short repeats it, and a step that
//! fails keeps the marker with its reason, for the owner to read and the next start to retry.
//!
//! The only folder ever erased is `<persona_roots>/<id>`, the one the assistant made for the
//! persona, and only when it is still the folder the owner agreed to, not merely its path, and
//! nothing about it is unusual ([`own_folder`]). Whatever is left in place is listed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use assistant_engine::{Engine, PersonaRetired, PersonaUse};
use serde::{Deserialize, Serialize};

use crate::dirs::AssistantDirs;
use crate::persona_erase::{
    Folder, Identity, Kept, erase_file, erase_locks, erase_tree, measure, settle_skills,
};
use crate::persona_host::HostCore;
use crate::personas::{Persona, Roster, definition_file, deletion_marker};

/// Why nothing written to a paused persona is delivered.
pub(crate) const PAUSED: &str = "this persona is paused: resume it in Personas to write to it";

/// Where a deletion stands, as its marker says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    /// Confirmed; its data is to be erased, or partly is, once the engine holds its record.
    Pending,
    /// Nothing is left to erase. Kept for a built-in persona, which would otherwise come back,
    /// and for a report the owner has not read yet.
    Erased,
}

/// The folder the owner agreed to erase.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Agreed {
    path: PathBuf,
    #[serde(flatten)]
    identity: Identity,
}

/// `<personas_dir>/<id>.deleted`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Marker {
    stage: Stage,
    /// Which deletion this is; the engine's record names it too.
    #[serde(default)]
    deletion: String,
    folder: Option<Agreed>,
    /// The working folder its definition named, left in place.
    root: Option<PathBuf>,
    /// The skills the host had installed, by name, with the digest of their text.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    skills: BTreeMap<String, String>,
    /// What was left in place, until the owner has read it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    kept: Vec<Kept>,
    /// Why the last attempt to erase stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    /// A built-in persona this home never had: offered to be added, not to be restored.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    never: bool,
}

impl Marker {
    fn erased(kept: Vec<Kept>) -> Self {
        Self {
            stage: Stage::Erased,
            deletion: String::new(),
            folder: None,
            root: None,
            skills: BTreeMap::new(),
            kept,
            error: None,
            never: false,
        }
    }
}

/// What the engine records of deletion `deletion`: its name, and which file `engine.db` is. A
/// restored or copied home holds the same text in another file, so a deletion confirmed in the
/// first home never runs in the second.
fn record(engine: &Engine, deletion: &str) -> Result<String, String> {
    let path = engine.database_path();
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(&meta);
    #[cfg(not(unix))]
    let inode = 0_u64;
    // An inode number is given again once its file is gone; its creation time is not. A file
    // system that keeps none leaves the inode and the path.
    let born = meta
        .created()
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |at| at.as_nanos());
    let path = std::fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(format!("{deletion} {inode} {born} {}", path.display()))
}

/// Whether the engine, whose records are `known`, let `id` go for this very deletion.
fn matches(engine: &Engine, known: &BTreeMap<String, String>, id: &str, marker: &Marker) -> bool {
    !marker.deletion.is_empty()
        && known.get(id).is_some_and(|known| {
            record(engine, &marker.deletion).is_ok_and(|expected| *known == expected)
        })
}

/// Gives a home that was never used the Coordinator alone: the other built-in personas are set
/// aside as deleted ones are, so that the same button brings each of them. A home is used once it
/// has an engine, so this is called before the engine is opened; stopped halfway, the next start
/// finishes. A definition the owner wrote, and a persona he already talked to, stay.
pub(crate) fn begin_new_home(dirs: &AssistantDirs) -> Result<(), String> {
    if is_there(&dirs.engine_db()) {
        return Ok(());
    }
    for (persona, text) in crate::personas::BUILTIN {
        let id = persona.id();
        let definition = definition_file(&dirs.personas_dir, &persona);
        // Bosco's own text may be there already: installing the service reads the definitions.
        let found = std::fs::read(&definition).ok();
        let boscos = std::iter::once(&(persona.clone(), text))
            .chain(&crate::personas::EARLIER)
            .any(|(of, text)| *of == persona && found.as_deref() == Some(text.as_bytes()));
        let his = is_there(&definition) && !boscos;
        if persona.is_coordinator()
            || his
            || is_there(&history(dirs, id))
            || is_there(&deletion_marker(&dirs.personas_dir, id))
        {
            continue;
        }
        let marker = Marker {
            never: true,
            ..Marker::erased(Vec::new())
        };
        write_marker(&dirs.personas_dir, id, &marker)?;
    }
    Ok(())
}

/// Where the definition of a deleted persona waits, out of reach of any release.
fn aside(personas_dir: &Path, id: &str) -> PathBuf {
    personas_dir.join(format!("{id}.md.deleted"))
}

fn is_regular(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
}

fn is_there(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Puts back a definition moved aside, never over one that is there.
fn put_back(personas_dir: &Path, id: &str) -> Result<(), String> {
    let (from, to) = (
        aside(personas_dir, id),
        personas_dir.join(format!("{id}.md")),
    );
    if !is_regular(&from) || is_there(&to) {
        return Ok(());
    }
    std::fs::rename(&from, &to).map_err(|e| format!("{}: {e}", from.display()))
}

/// Something to settle before the persona can be deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Blocker {
    /// `turn_running`, `task_running`, `workflow`, `mission`, `telegram_topic` or
    /// `telegram_unreadable`.
    pub code: &'static str,
    pub message: String,
    /// The tasks, workflows, missions or topics concerned.
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Item {
    pub id: String,
    pub title: String,
}

/// What deleting a persona would do now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct DeletionView {
    pub persona: String,
    /// A built-in persona can be brought back with its default definition.
    pub builtin: bool,
    pub conversations: u64,
    /// Remembered facts, removed ones included: the register kept their text.
    pub facts: u64,
    /// The folder that is erased, with whatever the persona adds to it until the next start;
    /// `null` when there is none, or it is kept.
    pub folder: Option<Folder>,
    pub kept: Vec<Kept>,
    /// Tasks that become the owner's.
    pub open_tasks: u64,
    pub blockers: Vec<Blocker>,
}

/// A deletion that was confirmed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Deleted {
    pub persona: String,
    /// `deleted`: the persona and its data are gone. `failed`: it is gone and the erasing of
    /// its data is tried again at the next start.
    pub state: &'static str,
    /// Open tasks now the owner's.
    pub tasks: u64,
    /// Rights on workflows revoked.
    pub grants: u64,
}

/// A refused deletion. Nothing changed.
#[derive(Debug, thiserror::Error)]
pub(crate) enum DeleteError {
    #[error("the Coordinator cannot be deleted: Bosco does not work without it")]
    Protected,
    #[error("type the persona's id to confirm")]
    Unconfirmed,
    #[error("the folder to erase is not the one that was shown; read it again")]
    Changed,
    #[error("something still depends on this persona")]
    InUse(Vec<Blocker>),
    #[error("{0}")]
    Failed(String),
}

/// A persona not served now, or no longer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Change {
    pub persona: String,
    pub builtin: bool,
    /// `created` (a definition written outside the page, served from the next start), `erasing`
    /// (deleted, its data being erased), `failed` (erasing stopped, tried again at the next
    /// start), `unmatched` (a marker the engine has no record for: nothing is erased, the persona
    /// is not served until the owner keeps it), `kept` (deleted, something left in place) or
    /// `deleted` (a built-in persona that can be restored).
    pub state: &'static str,
    /// What was left in place.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<Kept>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A refused restore of a built-in persona.
#[derive(Debug, thiserror::Error)]
pub(crate) enum RestoreError {
    #[error("no built-in persona with this id was deleted")]
    NotDeleted,
    #[error("its data is not erased yet; restart Bosco first")]
    Pending,
    #[error("{0}")]
    Failed(String),
}

/// A refused [`dismiss`].
#[derive(Debug, thiserror::Error)]
pub(crate) enum DismissError {
    #[error("no deletion of this persona is recorded")]
    NotDeleted,
    #[error("this deletion is confirmed; it finishes at Bosco's next start")]
    Pending,
    #[error("{0} is not a file Bosco wrote; move it away by hand first")]
    ByHand(PathBuf),
    #[error("{0}")]
    Failed(String),
}

fn lies_in(path: &Path, folder: &Path) -> bool {
    path.starts_with(folder) || folder.starts_with(path)
}

/// What the other personas and the running host say about the folders in use.
pub(crate) struct Surroundings<'a> {
    pub dirs: &'a AssistantDirs,
    /// The definitions of the personas that stay.
    pub roster: &'a Roster,
    /// Every working folder that is not to be erased: the other personas' running folders, the
    /// roots other deletions left in place.
    pub in_use: Vec<PathBuf>,
    pub withnav: &'a [PathBuf],
    pub boundary: Option<&'a Path>,
}

/// `persona`'s own folder, `<persona_roots>/<id>`, when it may be erased: `Ok(None)` when it does
/// not exist, and why it is kept otherwise. `roots` are the working folders its definitions name.
///
/// Kept unless all of this holds: the assistant chose the place (`bosco.json` does not move
/// `persona_roots`, which could then name any folder of the owner's); neither it nor its parent is
/// a symbolic link; it is a folder, apart from the assistant's and WithNav's own folders, from
/// every other persona's and from a working folder the owner named; it is in no Git checkout and
/// holds none; and it can be read whole with no other file system mounted in it.
pub(crate) fn own_folder(
    around: &Surroundings<'_>,
    persona: &Persona,
    roots: &[PathBuf],
) -> Result<Option<Folder>, Kept> {
    let parent = &around.dirs.persona_roots;
    let own = parent.join(persona.id());
    let keep = |code: &str, detail: String| Err(Kept::new(&own, code, detail));
    let meta = match std::fs::symlink_metadata(&own) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return keep("unreadable", error.to_string()),
    };
    match std::fs::read(around.dirs.config_dir.join(crate::dirs::SETTINGS_FILE)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return keep("unreadable", format!("bosco.json: {error}")),
        Ok(bytes) => match serde_json::from_slice::<serde_json::Value>(&bytes) {
            Ok(settings) if settings.get("persona_roots").is_none_or(|v| v.is_null()) => {}
            Ok(_) => {
                return keep(
                    "moved",
                    "bosco.json moves the personas' folders to a place of yours".into(),
                );
            }
            Err(error) => return keep("unreadable", format!("bosco.json: {error}")),
        },
    }
    for path in [parent, &own] {
        match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.is_symlink() => {
                return keep("link", format!("{} is a symbolic link", path.display()));
            }
            Ok(_) => {}
            Err(error) => return keep("unreadable", format!("{}: {error}", path.display())),
        }
    }
    if !meta.is_dir() {
        return keep("unreadable", "it is not a folder".into());
    }
    if let Some(root) = roots
        .iter()
        .find(|root| **root != own && lies_in(root, &own))
    {
        return keep(
            "overlap",
            format!(
                "it overlaps the working folder you chose, {}",
                root.display()
            ),
        );
    }
    let others: Vec<PathBuf> = around
        .roster
        .personas()
        .filter(|other| *other != persona)
        .map(|other| {
            around
                .roster
                .definition(other)
                .and_then(|definition| definition.root.clone())
                .unwrap_or_else(|| parent.join(other.id()))
        })
        .chain(around.in_use.iter().cloned())
        .collect();
    let others: Vec<&Path> = others.iter().map(PathBuf::as_path).collect();
    match around
        .dirs
        .root_refusal_below(&own, &others, around.withnav, around.boundary)
    {
        Ok(None) => {}
        Ok(Some(why)) => return keep("overlap", why),
        Err(error) => return keep("unreadable", error.to_string()),
    }
    measure(&own).map(Some)
}

/// What SQLite keeps beside a database.
const SIDE_FILES: [&str; 3] = ["-wal", "-shm", "-journal"];

fn beside(database: &Path, suffix: &str) -> PathBuf {
    let mut path = database.to_path_buf().into_os_string();
    path.push(suffix);
    PathBuf::from(path)
}

/// The conversations of the database `path`, subagents' included, and how many the owner sees.
fn conversations(path: &Path) -> Result<(Vec<String>, u64), String> {
    // Anything but a file is not the assistant's database, and is not read as one.
    if !is_regular(path) {
        return Ok((Vec::new(), 0));
    }
    // SQLite would follow a link there, or fail without naming what is in its way.
    for side in SIDE_FILES.map(|suffix| beside(path, suffix)) {
        if is_there(&side) && !is_regular(&side) {
            return Err(format!(
                "{} is not a file of the database; move it away",
                side.display()
            ));
        }
    }
    let read = || -> rusqlite::Result<(Vec<String>, u64)> {
        let db = rusqlite::Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        let ids = db
            .prepare("SELECT id FROM sessions")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let roots: i64 = db.query_row(
            "SELECT count(*) FROM sessions WHERE id NOT IN (SELECT child_id FROM child_links)",
            [],
            |r| r.get(0),
        )?;
        Ok((ids, roots.unsigned_abs()))
    };
    read().map_err(|error| format!("{}: {error}", path.display()))
}

fn history(dirs: &AssistantDirs, id: &str) -> PathBuf {
    dirs.data_dir.join("personas").join(format!("{id}.db"))
}

fn read_marker(path: &Path) -> Result<Marker, String> {
    if !is_regular(path) {
        return Err(format!("{} is not a file", path.display()));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn write_marker(personas_dir: &Path, id: &str, marker: &Marker) -> Result<(), String> {
    let path = deletion_marker(personas_dir, id);
    let bytes = serde_json::to_vec_pretty(marker).map_err(|e| e.to_string())?;
    crate::persona_editor::write_atomically(&path, &bytes)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// The ids of the deleted personas and their markers; an unreadable marker keeps its reason.
fn markers(personas_dir: &Path) -> Vec<(String, Result<Marker, String>)> {
    let Ok(entries) = std::fs::read_dir(personas_dir) else {
        return Vec::new();
    };
    let mut found: Vec<_> = entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter_map(|name| Some(name.strip_suffix(".deleted")?.to_owned()))
        .filter(|id| !id.starts_with('.') && deletable(id).is_some())
        .map(|id| {
            let marker = read_marker(&deletion_marker(personas_dir, &id));
            (id, marker)
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// The persona `id` names, when it is one the owner may delete.
fn deletable(id: &str) -> Option<Persona> {
    Persona::conversational(id)
        .or_else(|| Persona::custom(id).ok())
        .filter(|persona| !persona.is_coordinator())
}

/// The working folders deletions left in place, which no later deletion may erase.
fn kept_roots(personas_dir: &Path, except: &str) -> Vec<PathBuf> {
    markers(personas_dir)
        .into_iter()
        .filter(|(id, _)| id != except)
        .filter_map(|(_, marker)| marker.ok()?.root)
        .collect()
}

fn items(found: &[assistant_engine::NamedUse]) -> Vec<Item> {
    found
        .iter()
        .map(|item| Item {
            id: item.id.clone(),
            title: item.title.clone(),
        })
        .collect()
}

fn engine_blockers(found: &PersonaUse) -> Vec<Blocker> {
    let mut blockers = Vec::new();
    let mut add = |code, message: &str, items: Vec<Item>| {
        if !items.is_empty() {
            blockers.push(Blocker {
                code,
                message: message.to_owned(),
                items,
            });
        }
    };
    add(
        "task_running",
        "a task of this persona is running: stop it, or wait for its end",
        items(&found.running_tasks),
    );
    add(
        "workflow",
        "an approved workflow runs as this persona or gives it tasks: approve a version that \
         names another persona first",
        found
            .workflows
            .iter()
            .map(|id| Item {
                id: id.clone(),
                title: id.clone(),
            })
            .collect(),
    );
    add(
        "mission",
        "a mission is scheduled for this persona: stop it first",
        items(&found.missions),
    );
    blockers
}

/// The Telegram topics that talk to `persona`. A file that cannot be read is a refusal too: it
/// may name the persona.
fn telegram_blocker(config_dir: &Path, persona: &str) -> Option<Blocker> {
    match crate::telegram::config(config_dir) {
        Ok(config) => {
            let topics: Vec<Item> = config
                .and_then(|config| config.forum)
                .map(|forum| forum.topics)
                .unwrap_or_default()
                .into_iter()
                .filter(|(_, id)| id == persona)
                .map(|(topic, _)| Item {
                    id: topic.to_string(),
                    title: format!("topic {topic}"),
                })
                .collect();
            (!topics.is_empty()).then(|| Blocker {
                code: "telegram_topic",
                message: "a Telegram topic talks to this persona: give the topic to another one, \
                          or remove it, first"
                    .into(),
                items: topics,
            })
        }
        Err(error) => Some(Blocker {
            code: "telegram_unreadable",
            message: format!("whether a Telegram topic talks to this persona is unknown: {error}"),
            items: vec![],
        }),
    }
}

/// Whether a turn of `persona` runs, or waits for the owner's answer, in this host.
async fn turn_running(core: &HostCore, persona: &Persona) -> Result<bool, String> {
    let (Some(service), Some(root)) = (core.service(persona), core.root(persona)) else {
        return Ok(false);
    };
    if service.is_turn_running() {
        return Ok(true);
    }
    let rows = service
        .list(&root.to_string_lossy())
        .await
        .map_err(|error| error.to_string())?;
    for row in rows.iter().filter(|row| row.live) {
        // A turn stopped on a permission card is not running, and goes on once answered.
        if let Ok(handle) = service.routable_handle(row.id).await
            && handle.status.waiting_request().is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The working folders `persona`'s definitions name: the running one's and the one in effect.
fn named_roots(core: &HostCore, persona: &Persona) -> Vec<PathBuf> {
    let named = core
        .live
        .current()
        .definition(persona)
        .and_then(|d| d.root.clone());
    named.into_iter().chain(core.root(persona)).collect()
}

/// The skills this host installed for `persona`, by name, with the digest of their text.
fn installed_skills(core: &HostCore, persona: &Persona) -> BTreeMap<String, String> {
    crate::persona_host::shipped_skills(persona, core.live.current().definition(persona))
        .into_iter()
        .map(|(name, text)| {
            (
                name.to_owned(),
                crate::persona_editor::digest(text.as_bytes()),
            )
        })
        .collect()
}

/// What deleting `persona` would do now; reads only.
///
/// # Errors
/// [`DeleteError::Protected`] for the Coordinator, or a store that cannot be read.
pub(crate) async fn view(
    core: &Arc<HostCore>,
    persona: &Persona,
) -> Result<DeletionView, DeleteError> {
    if persona.is_coordinator() {
        return Err(DeleteError::Protected);
    }
    let mut blockers = Vec::new();
    if turn_running(core, persona)
        .await
        .map_err(DeleteError::Failed)?
    {
        blockers.push(Blocker {
            code: "turn_running",
            message: "a conversation with this persona is working, or waits for your answer: stop \
                      it, or wait for its end"
                .into(),
            items: vec![],
        });
    }
    let core = Arc::clone(core);
    let persona = persona.clone();
    tokio::task::spawn_blocking(move || {
        let failed = |error: String| DeleteError::Failed(error);
        let id = persona.id();
        let used = core
            .engine
            .persona_use(id)
            .map_err(|e| failed(e.to_string()))?;
        blockers.extend(engine_blockers(&used));
        blockers.extend(telegram_blocker(&core.dirs.config_dir, id));
        let (_, conversations) = conversations(&history(&core.dirs, id)).map_err(failed)?;
        let facts = match &core.memory {
            Some(store) => crate::persona_memory::count_all(store, &persona)
                .map_err(|e| failed(e.to_string()))?,
            None => return Err(failed("the personas' memory cannot be read".into())),
        };
        let own = core.dirs.persona_roots.join(id);
        let named = named_roots(&core, &persona);
        let mut kept: Vec<Kept> = Vec::new();
        for root in named.iter().filter(|root| **root != own) {
            if !kept.iter().any(|k| &k.path == root) {
                kept.push(Kept::new(root, "elsewhere", "you chose this folder"));
            }
        }
        let live = core.live.current();
        let mut in_use = kept_roots(&core.dirs.personas_dir, id);
        in_use.extend(
            core.roots()
                .into_iter()
                .filter(|(other, _)| *other != persona && live.definition(other).is_some())
                .map(|(_, root)| root),
        );
        kept.extend(
            settle_skills(
                &core.dirs.personas_dir.join(id),
                &installed_skills(&core, &persona),
                false,
            )
            .map_err(failed)?,
        );
        let around = Surroundings {
            dirs: &core.dirs,
            roster: &live,
            in_use,
            withnav: &core.withnav,
            boundary: core.boundary.as_deref(),
        };
        let folder = match own_folder(&around, &persona, &named) {
            Ok(folder) => folder,
            Err(why) => {
                kept.push(why);
                None
            }
        };
        Ok(DeletionView {
            persona: id.to_owned(),
            builtin: Persona::conversational(id).is_some(),
            conversations,
            facts,
            folder,
            kept,
            open_tasks: used.open_tasks,
            blockers,
        })
    })
    .await
    .map_err(|error| DeleteError::Failed(error.to_string()))?
}

/// Deletes `persona`, `confirm` being its id as the owner typed it and `folder` the folder the
/// owner was shown as erased. The persona is gone when this returns; its data is erased at the
/// next start. Run it to its end: dropped half-way, the next start completes or withdraws it.
///
/// # Errors
/// A refusal ([`DeleteError`]); nothing has then changed.
pub(crate) async fn request(
    core: &Arc<HostCore>,
    persona: &Persona,
    confirm: &str,
    folder: Option<&Path>,
) -> Result<Deleted, DeleteError> {
    let id = persona.id();
    if persona.is_coordinator() {
        return Err(DeleteError::Protected);
    }
    if confirm != id {
        return Err(DeleteError::Unconfirmed);
    }
    // No definition is saved or created meanwhile.
    let _edits = core.edits.lock().await;
    let shown = view(core, persona).await?;
    if !shown.blockers.is_empty() {
        return Err(DeleteError::InUse(shown.blockers));
    }
    let agreed = shown.folder.map(|folder| Agreed {
        path: folder.path,
        identity: folder.identity,
    });
    if agreed.as_ref().map(|agreed| agreed.path.as_path()) != folder {
        return Err(DeleteError::Changed);
    }
    let personas_dir = &core.dirs.personas_dir;
    let before = core.live.current();
    let deletion = ulid::Ulid::generate().to_string();
    let recorded = record(&core.engine, &deletion).map_err(DeleteError::Failed)?;
    let marker = Marker {
        stage: Stage::Pending,
        deletion,
        folder: agreed,
        root: named_roots(core, persona).into_iter().next_back(),
        skills: installed_skills(core, persona),
        kept: Vec::new(),
        error: None,
        never: false,
    };
    write_marker(personas_dir, id, &marker).map_err(DeleteError::Failed)?;
    let marker = marker.clone();
    // From here no route, task, mission, workflow or delegation finds the persona: what could
    // have started since the look above is looked for once more, then the engine lets go.
    let mut roster = (*before).clone();
    roster.remove(persona);
    core.live.set(Arc::new(roster));
    core.engine
        .set_personas(core.live.current().personas().map(Persona::id));
    let retired = match turn_running(core, persona).await {
        Ok(false) => match core.engine.retire_persona(id, &recorded).await {
            Ok(PersonaRetired::Done { tasks, grants }) => Ok((tasks, grants)),
            Ok(PersonaRetired::InUse(found)) => Err(DeleteError::InUse(engine_blockers(&found))),
            Err(error) => Err(DeleteError::Failed(error.to_string())),
        },
        Ok(true) => Err(DeleteError::InUse(vec![Blocker {
            code: "turn_running",
            message: "a turn of this persona just started".into(),
            items: vec![],
        }])),
        Err(error) => Err(DeleteError::Failed(error)),
    };
    let (tasks, grants) = match retired {
        Ok(done) => done,
        Err(refused) => {
            if let Err(error) = std::fs::remove_file(deletion_marker(personas_dir, id)) {
                // The persona stays out: the next start would not serve it either.
                return Err(DeleteError::Failed(format!(
                    "{refused}, and the deletion could not be withdrawn: {error}"
                )));
            }
            core.live.set(Arc::clone(&before));
            core.engine.set_personas(before.personas().map(Persona::id));
            return Err(refused);
        }
    };
    // An earlier release knows no marker and would serve a definition it finds. The next start
    // erases it wherever it is, so a failure here only matters to such a release.
    let definition = definition_file(personas_dir, persona);
    if is_regular(&definition)
        && let Err(error) = std::fs::rename(&definition, aside(personas_dir, id))
    {
        tracing::warn!(persona = id, %error, "the deleted persona's definition was not moved aside");
    }
    core.retire(persona).await;
    let mut state = "deleted";
    // What is written of the owner is written under this lock, its erasing included.
    let _writes = core.memory_writes.lock().await;
    if let Err(error) = finish(&core.dirs, &core.engine, persona, marker.clone(), true).await {
        tracing::warn!(persona = id, %error, "the deletion is not finished");
        state = "failed";
        let failed = Marker {
            error: Some(error),
            ..marker
        };
        if let Err(error) = write_marker(personas_dir, id, &failed) {
            tracing::error!(persona = id, %error, "a failed deletion was not recorded");
        }
    }
    Ok(Deleted {
        persona: id.to_owned(),
        state,
        tasks,
        grants,
    })
}

/// The personas created, restored or deleted that the running host does not reflect yet, what
/// finished deletions left in place, and the built-in personas that can be restored.
pub(crate) fn changes(core: &HostCore) -> Result<Vec<Change>, String> {
    let personas_dir = &core.dirs.personas_dir;
    let known = core.engine.persona_deletions().map_err(|e| e.to_string())?;
    let deleted = markers(personas_dir);
    let mut found: Vec<Change> = deleted
        .iter()
        .map(|(id, marker)| {
            let builtin = Persona::conversational(id).is_some();
            let (state, kept, error) = match marker {
                Ok(marker) if marker.never && builtin => ("available", Vec::new(), None),
                Ok(marker) if marker.stage == Stage::Erased => match marker.kept.is_empty() {
                    _ if builtin => ("deleted", marker.kept.clone(), None),
                    false => ("kept", marker.kept.clone(), None),
                    true => ("unmatched", Vec::new(), None),
                },
                Ok(marker) if !matches(&core.engine, &known, id, marker) => {
                    ("unmatched", Vec::new(), None)
                }
                Ok(marker) => match &marker.error {
                    None => ("erasing", Vec::new(), None),
                    Some(error) => ("failed", Vec::new(), Some(error.clone())),
                },
                Err(error) => ("unmatched", Vec::new(), Some(error.clone())),
            };
            Change {
                persona: id.clone(),
                builtin,
                state,
                kept,
                error,
            }
        })
        .collect();
    let live = core.live.current();
    let waiting =
        |id: &str| live.persona(id).is_none() && !deleted.iter().any(|(deleted, _)| deleted == id);
    let mut created: Vec<String> = std::fs::read_dir(personas_dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter_map(|name| Some(name.strip_suffix(".md")?.to_owned()))
        .filter(|id| Persona::custom(id).is_ok())
        // A built-in persona whose marker was taken away is written at the next start.
        .chain(crate::personas::CONVERSATIONAL.map(|persona| persona.id().to_owned()))
        .filter(|id| waiting(id))
        .collect();
    created.sort();
    created.dedup();
    found.extend(created.into_iter().map(|id| Change {
        builtin: Persona::conversational(&id).is_some(),
        persona: id,
        state: "created",
        kept: Vec::new(),
        error: None,
    }));
    Ok(found)
}

/// Ends what a marker of `id` holds without erasing anything: a deletion the engine has no record
/// of is dropped, the persona served whole from the next start; the report of a finished one is
/// read. A confirmed deletion is not undone: its tasks and rights are gone already.
///
/// # Errors
/// [`DismissError`]; the marker is then still there.
pub(crate) async fn dismiss(core: &HostCore, id: &str) -> Result<(), DismissError> {
    let _edits = core.edits.lock().await;
    let personas_dir = &core.dirs.personas_dir;
    let path = deletion_marker(personas_dir, id);
    let Some(persona) = deletable(id).filter(|_| is_there(&path)) else {
        return Err(DismissError::NotDeleted);
    };
    if !is_regular(&path) {
        return Err(DismissError::ByHand(path));
    }
    let builtin = Persona::conversational(id).is_some();
    let known = core
        .engine
        .persona_deletions()
        .map_err(|e| DismissError::Failed(e.to_string()))?;
    let marker = read_marker(&path).ok();
    match &marker {
        Some(marker) if marker.stage == Stage::Erased && builtin => {
            return write_marker(personas_dir, id, &Marker::erased(Vec::new()))
                .map_err(DismissError::Failed);
        }
        Some(marker)
            if marker.stage == Stage::Pending && matches(&core.engine, &known, id, marker) =>
        {
            return Err(DismissError::Pending);
        }
        _ => {}
    }
    // Without its marker the next start reads this file, and refuses to run on anything else.
    let definition = definition_file(personas_dir, &persona);
    if is_there(&definition) && !is_regular(&definition) {
        return Err(DismissError::ByHand(definition));
    }
    put_back(personas_dir, id).map_err(DismissError::Failed)?;
    core.engine
        .forget_retired_persona(id)
        .await
        .map_err(|e| DismissError::Failed(e.to_string()))?;
    // Last: until then the next start reports the same marker again.
    erase_file(&path).map(drop).map_err(DismissError::Failed)?;
    serve_again(core, &persona).map_err(DismissError::Failed)
}

/// Serves `persona`, whose marker is gone, from its definition on disk.
fn serve_again(core: &HostCore, persona: &Persona) -> Result<(), String> {
    if core.live.current().persona(persona.id()).is_some() {
        return Ok(());
    }
    // Writes a built-in persona's default definition when it has none.
    let found = Roster::load(&core.dirs.personas_dir).map_err(|e| e.to_string())?;
    let Some(definition) = found.definition(persona) else {
        return Ok(());
    };
    let mut roster = (*core.live.current()).clone();
    roster.replace(persona, definition.clone());
    core.add_persona(Arc::new(roster), persona)
        .map_err(|e| e.to_string())
}

/// Brings back the built-in persona `id` with its default definition.
///
/// # Errors
/// [`RestoreError`]; nothing has then changed.
pub(crate) async fn restore(core: &HostCore, id: &str) -> Result<(), RestoreError> {
    let _edits = core.edits.lock().await;
    let path = deletion_marker(&core.dirs.personas_dir, id);
    let builtin =
        Persona::conversational(id).filter(|_| deletable(id).is_some() && is_there(&path));
    let Some(persona) = builtin else {
        return Err(RestoreError::NotDeleted);
    };
    match read_marker(&path).map_err(RestoreError::Failed)?.stage {
        Stage::Erased => {
            erase_file(&path).map_err(RestoreError::Failed)?;
            serve_again(core, &persona).map_err(RestoreError::Failed)
        }
        Stage::Pending => Err(RestoreError::Pending),
    }
}

/// Erases what `persona` holds outside the engine, except its definition. Returns what is left in
/// place, and why.
fn erase_data(
    dirs: &AssistantDirs,
    withnav: &[PathBuf],
    persona: &Persona,
    marker: &Marker,
) -> Result<Vec<Kept>, String> {
    use withnav_harness::permission::rules::{RuleFilter, RuleScope};
    let id = persona.id();
    // The other personas' folders are read first: without them no folder can be told apart.
    let roster = Roster::load(&dirs.personas_dir).map_err(|e| e.to_string())?;
    let database = history(dirs, id);
    let (sessions, _) = conversations(&database)?;
    let permissions = withnav_harness::permission::store::PermissionStore::open(&dirs.data_dir)
        .map_err(|e| e.to_string())?;
    for session in &sessions {
        permissions
            .forget_session(session)
            .map_err(|e| e.to_string())?;
    }
    for rule in permissions
        .list(&RuleFilter::default())
        .map_err(|e| e.to_string())?
    {
        let of_persona = match &rule.scope {
            RuleScope::Agent(agent) | RuleScope::AgentInWorkspace { agent, .. } => agent == id,
            RuleScope::Global | RuleScope::Project(_) => false,
        };
        if of_persona {
            permissions.revoke(rule.id).map_err(|e| e.to_string())?;
        }
    }
    drop(permissions);
    crate::persona_memory::erase_all(&dirs.data_dir, persona).map_err(|e| e.to_string())?;
    // What every persona reads stays, without the words of the conversations erased here.
    crate::persona_memory::forget_sources(&dirs.data_dir, &sessions).map_err(|e| e.to_string())?;
    let mut kept = Vec::new();
    // The database first: a journal without its database is never read again, and is erased by the
    // next attempt if this one stops here.
    kept.extend(erase_file(&database)?);
    for suffix in SIDE_FILES {
        kept.extend(erase_file(&beside(&database, suffix))?);
    }
    kept.extend(erase_locks(&beside(&database, ".instances"))?);
    if let Some(agreed) = &marker.folder {
        let around = Surroundings {
            dirs,
            roster: &roster,
            in_use: kept_roots(&dirs.personas_dir, id),
            withnav,
            boundary: None,
        };
        let named: Vec<PathBuf> = marker.root.iter().cloned().collect();
        match own_folder(&around, persona, &named) {
            Ok(Some(folder)) if folder.path != agreed.path => kept.push(Kept::new(
                &folder.path,
                "moved",
                "it is not the folder you agreed to erase",
            )),
            Ok(Some(folder)) if folder.identity != agreed.identity => kept.push(Kept::new(
                &folder.path,
                "replaced",
                "another folder took the place of the one you agreed to erase",
            )),
            Ok(Some(folder)) => erase_tree(&folder)?,
            Ok(None) => {}
            Err(why) => kept.push(why),
        }
    }
    kept.extend(settle_skills(
        &dirs.personas_dir.join(id),
        &marker.skills,
        true,
    )?);
    Ok(kept)
}

/// Takes `persona`'s own model out of the administration's assignments, as the owner's audited
/// change, so a persona made later under its id does not start with it. What cannot be done is
/// left and returned: it holds none of the persona's data.
async fn forget_assignment(
    dirs: &AssistantDirs,
    engine: &Engine,
    persona: &Persona,
    served: bool,
) -> Result<Option<Kept>, String> {
    let id = persona.id();
    let file = dirs.config_dir.join("config.json");
    let in_file = || {
        withnav_harness::settings::load(&dirs.config_dir)
            .ok()
            .and_then(|settings| settings.agent_assignment(id).ok().flatten())
            .is_some()
    };
    let stored = engine
        .admin_state()
        .map_err(|e| e.to_string())?
        .agents
        .iter()
        .any(|assignment| assignment.role == id);
    if !stored && !in_file() {
        return Ok(None);
    }
    // Before any persona runs, nothing gave the engine its administration: the same one the
    // host gives it later, over the personas that stay.
    if !served {
        let roster = Roster::load(&dirs.personas_dir).map_err(|e| e.to_string())?;
        let databases = roster
            .personas()
            .map(|other| (other.id().to_owned(), history(dirs, other.id())))
            .collect();
        engine.set_admin_environment(Arc::new(crate::admin::HostAdmin::new(
            dirs.config_dir.clone(),
            dirs.models_path(),
            dirs.personas_dir.clone(),
            roster,
            databases,
        )));
    }
    let removed = match engine.import_admin_documents().await {
        Ok(_) => engine.remove_agent_assignment(id).await,
        Err(error) => Err(error),
    };
    Ok(match removed {
        Ok(_) if !in_file() => None,
        Ok(_) => Some(Kept::new(
            &file,
            "assignment",
            format!("agents.{id} was written there by hand"),
        )),
        Err(error) => Some(Kept::new(
            &file,
            "assignment",
            format!("agents.{id} could not be removed: {error}"),
        )),
    })
}

/// Finishes one deletion the engine holds the record of, and says how it ended.
async fn finish(
    dirs: &AssistantDirs,
    engine: &Engine,
    persona: &Persona,
    marker: Marker,
    served: bool,
) -> Result<String, String> {
    let id = persona.id();
    let mut kept = {
        let (dirs, persona) = (dirs.clone(), persona.clone());
        tokio::task::spawn_blocking(move || {
            erase_data(&dirs, &crate::dirs::withnav_dirs(), &persona, &marker)
        })
        .await
        .map_err(|e| e.to_string())??
    };
    kept.extend(forget_assignment(dirs, engine, persona, served).await?);
    for definition in [
        aside(&dirs.personas_dir, id),
        definition_file(&dirs.personas_dir, persona),
    ] {
        kept.extend(erase_file(&definition)?);
    }
    let line = if kept.is_empty() {
        format!("deleted {id}: its conversations, memory and files are erased")
    } else {
        let left: Vec<String> = kept
            .iter()
            .map(|kept| format!("{} ({})", kept.path.display(), kept.detail))
            .collect();
        format!("deleted {id}; left in place: {}", left.join(", "))
    };
    // The marker before the engine's record: stopped in between, the next start drops the record.
    if Persona::conversational(id).is_some() || !kept.is_empty() {
        write_marker(&dirs.personas_dir, id, &Marker::erased(kept))?;
    } else {
        erase_file(&deletion_marker(&dirs.personas_dir, id))?;
    }
    engine
        .forget_retired_persona(id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(line)
}

/// Erases what the personas deleted before this start left, and returns one line per deletion.
/// Call it once `engine` is open and before any persona is served: nothing else then has their
/// databases open. One that fails is recorded for the owner and tried again at the next start;
/// its persona is not served meanwhile.
pub async fn finish_deletions(dirs: &AssistantDirs, engine: &Engine) -> Vec<String> {
    let mut lines = Vec::new();
    let known = match engine.persona_deletions() {
        Ok(known) => known,
        Err(error) => return vec![format!("the deletions cannot be read: {error}")],
    };
    let found = markers(&dirs.personas_dir);
    for id in known.keys() {
        let ended = match found.iter().find(|(marked, _)| marked == id) {
            // Finished but for this record, or its marker was taken away by hand: the persona's
            // definition, if it is still there, is served again.
            None => put_back(&dirs.personas_dir, id).is_ok(),
            Some((_, marker)) => matches!(marker, Ok(marker) if marker.stage == Stage::Erased),
        };
        if ended && let Err(error) = engine.forget_retired_persona(id).await {
            lines.push(format!(
                "the record of deleting {id} was not dropped: {error}"
            ));
        }
    }
    for (id, marker) in found {
        let Some(persona) = deletable(&id) else {
            continue;
        };
        let marker = match marker {
            Ok(marker) if marker.stage == Stage::Erased => continue,
            Ok(marker) if matches(engine, &known, &id, &marker) => marker,
            _ => {
                lines.push(format!(
                    "{id} is marked as deleted, but that was not confirmed in this home; nothing \
                     is erased: see Personas"
                ));
                continue;
            }
        };
        match finish(dirs, engine, &persona, marker.clone(), false).await {
            Ok(line) => lines.push(line),
            Err(error) => {
                lines.push(format!(
                    "the deletion of {id} is not finished ({error}); the next start tries again"
                ));
                let failed = Marker {
                    error: Some(error),
                    ..marker
                };
                if let Err(error) = write_marker(&dirs.personas_dir, &id, &failed) {
                    tracing::error!(persona = id, %error, "a failed deletion was not recorded");
                }
            }
        }
    }
    lines
}

#[cfg(test)]
#[path = "persona_lifecycle_tests.rs"]
mod tests;
