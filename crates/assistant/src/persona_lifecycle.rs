//! Pausing a persona, and deleting one with everything it holds.
//!
//! A pause is the engine's ([`assistant_engine::Engine::pause_persona`]); the channels the owner
//! writes through refuse a new message with [`PAUSED`].
//!
//! A deletion has two halves, because a conversation database stays open for as long as the
//! persona's session service exists, which is until the process ends:
//!
//! 1. **When the owner confirms** ([`request`]): a marker file (`<personas_dir>/<id>.deleted`) is
//!    written, the persona leaves the definitions in effect, the engine gives its open tasks to
//!    the owner and revokes its rights, and its sessions and MCP servers are closed. From the
//!    marker on no start ever serves it again ([`crate::personas::Roster::load`]).
//! 2. **At the next start, before any persona is served** ([`finish_deletions`]): its
//!    conversations, remembered facts, permission rules, own folder and skills are erased, and
//!    its definition file last.
//!
//! Every step of the second half may be done again: a start cut short repeats it, and a step that
//! fails keeps the marker with its reason, for the owner to read and the next start to retry. A
//! marker whose first half never finished is completed the same way, or withdrawn, the persona
//! being then served whole again, when something came to depend on the persona meanwhile.
//!
//! The only folder ever erased is `<persona_roots>/<id>`, the one the assistant made for the
//! persona, and only when the owner was shown it and nothing about it is unusual ([`own_folder`]).
//! Any other working folder is the owner's and is left as it is.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use assistant_engine::{Engine, PersonaRetired, PersonaUse};
use serde::{Deserialize, Serialize};

use crate::dirs::AssistantDirs;
use crate::persona_host::HostCore;
use crate::personas::{Persona, Roster, definition_file, deletion_marker};

/// Why nothing written to a paused persona is delivered.
pub(crate) const PAUSED: &str = "this persona is paused: resume it in Personas to write to it";

/// Where a deletion stands, as its marker says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    /// Confirmed; the engine may not have let go of the persona yet, and nothing is erased.
    Requested,
    /// The engine let go: its data is to be erased, or partly is.
    Erasing,
    /// Nothing is left. Kept for a built-in persona, which would otherwise come back.
    Erased,
}

/// `<personas_dir>/<id>.deleted`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Marker {
    stage: Stage,
    /// The folder the owner agreed to erase; no other one is erased later.
    folder: Option<PathBuf>,
    /// The working folder its definition named, left in place.
    root: Option<PathBuf>,
    /// Why the last attempt to erase stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// A persona's folder as the owner is shown it before it is erased.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Folder {
    pub path: PathBuf,
    pub files: u64,
    pub bytes: u64,
    /// Symbolic links in it: the links go, what they point to stays.
    pub links: u64,
}

/// A folder that is not erased, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Kept {
    pub path: PathBuf,
    /// `elsewhere`, `moved`, `link`, `overlap`, `mount` or `unreadable`.
    pub code: &'static str,
    pub detail: String,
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
    /// The folder that is erased; `null` when there is none, or it is kept.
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
    /// `pending_restart`: the persona is gone, its data is erased at the next start.
    pub state: &'static str,
    /// Open tasks now the owner's.
    pub tasks: u64,
    /// Rights on workflows revoked.
    pub grants: u64,
}

/// A refused deletion. Nothing changed.
#[derive(Debug, thiserror::Error)]
pub(crate) enum DeleteError {
    #[error("the Coordinator cannot be deleted: the assistant does not work without it")]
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
    /// `created` (served from the next start), `pending_restart` (deleted, erased at the next
    /// start), `failed` (erasing stopped, tried again at the next start) or `deleted` (a built-in
    /// persona that can be restored).
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A refused restore of a built-in persona.
#[derive(Debug, thiserror::Error)]
pub(crate) enum RestoreError {
    #[error("no built-in persona with this id was deleted")]
    NotDeleted,
    #[error("its data is not erased yet; restart the assistant first")]
    Pending,
    #[error("{0}")]
    Failed(String),
}

fn lies_in(path: &Path, folder: &Path) -> bool {
    path.starts_with(folder) || folder.starts_with(path)
}

/// The mount points of this process's view of the file system; empty where the system does not
/// say, the device comparison of [`measure`] then being the only check.
fn mount_points() -> Vec<PathBuf> {
    let Ok(table) = std::fs::read_to_string("/proc/self/mountinfo") else {
        return Vec::new();
    };
    // The fifth field, with space, tab, newline and backslash written as octal escapes.
    table
        .lines()
        .filter_map(|line| line.split(' ').nth(4))
        .map(|field| {
            PathBuf::from(
                field
                    .replace("\\040", " ")
                    .replace("\\011", "\t")
                    .replace("\\012", "\n")
                    .replace("\\134", "\\"),
            )
        })
        .collect()
}

/// Counts what is in `folder` without following a link or entering another file system.
///
/// # Errors
/// Why the folder must be kept: a part of it cannot be read, or another file system is mounted
/// in it.
fn measure(folder: &Path) -> Result<Folder, (&'static str, String)> {
    let unreadable =
        |path: &Path, error: std::io::Error| ("unreadable", format!("{}: {error}", path.display()));
    if let Some(mount) = mount_points()
        .into_iter()
        .find(|mount| mount.starts_with(folder))
    {
        return Err(("mount", format!("{} is a mount point", mount.display())));
    }
    #[cfg(unix)]
    let device = |meta: &std::fs::Metadata| std::os::unix::fs::MetadataExt::dev(meta);
    #[cfg(not(unix))]
    let device = |_: &std::fs::Metadata| 0_u64;
    let own = device(&std::fs::symlink_metadata(folder).map_err(|e| unreadable(folder, e))?);
    let mut found = Folder {
        path: folder.to_path_buf(),
        files: 0,
        bytes: 0,
        links: 0,
    };
    let mut pending = vec![folder.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).map_err(|e| unreadable(&dir, e))? {
            let path = entry.map_err(|e| unreadable(&dir, e))?.path();
            let meta = std::fs::symlink_metadata(&path).map_err(|e| unreadable(&path, e))?;
            if meta.is_symlink() {
                found.links += 1;
            } else if device(&meta) != own {
                return Err(("mount", format!("{} is another disk", path.display())));
            } else if meta.is_dir() {
                pending.push(path);
            } else {
                found.files += 1;
                found.bytes += meta.len();
            }
        }
    }
    Ok(found)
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
/// Kept unless all of this holds: the assistant chose the place (`assistant.json` does not move
/// `persona_roots`, which could then name any folder of the owner's); neither it nor its parent is
/// a symbolic link; it is a folder, apart from the assistant's and WithNav's own folders, from
/// every other persona's and from a working folder the owner named; no Git checkout holds it; and
/// it can be read whole with no other file system mounted in it.
pub(crate) fn own_folder(
    around: &Surroundings<'_>,
    persona: &Persona,
    roots: &[PathBuf],
) -> Result<Option<Folder>, Kept> {
    let parent = &around.dirs.persona_roots;
    let own = parent.join(persona.id());
    let keep = |code: &'static str, detail: String| {
        Err(Kept {
            path: own.clone(),
            code,
            detail,
        })
    };
    let meta = match std::fs::symlink_metadata(&own) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return keep("unreadable", error.to_string()),
    };
    match std::fs::read(around.dirs.config_dir.join(crate::dirs::SETTINGS_FILE)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return keep("unreadable", format!("assistant.json: {error}")),
        Ok(bytes) => match serde_json::from_slice::<serde_json::Value>(&bytes) {
            Ok(settings) if settings.get("persona_roots").is_none_or(|v| v.is_null()) => {}
            Ok(_) => {
                return keep(
                    "moved",
                    "assistant.json moves the personas' folders to a place of yours".into(),
                );
            }
            Err(error) => return keep("unreadable", format!("assistant.json: {error}")),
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
    match measure(&own) {
        Ok(folder) => Ok(Some(folder)),
        Err((code, detail)) => keep(code, detail),
    }
}

/// The conversations of the database `path`, subagents' included, and how many the owner sees.
fn conversations(path: &Path) -> Result<(Vec<String>, u64), String> {
    if !path.exists() {
        return Ok((Vec::new(), 0));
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
    let (Some(service), Some(root)) = (core.services.get(persona), core.roots.get(persona)) else {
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
    [&core.started, &core.live.current()]
        .into_iter()
        .filter_map(|roster| roster.definition(persona)?.root.clone())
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
                kept.push(Kept {
                    path: root.clone(),
                    code: "elsewhere",
                    detail: "you chose this folder".into(),
                });
            }
        }
        let live = core.live.current();
        let mut in_use = kept_roots(&core.dirs.personas_dir, id);
        in_use.extend(
            core.roots
                .iter()
                .filter(|(other, _)| **other != persona && live.definition(*other).is_some())
                .map(|(_, root)| root.clone()),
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
    let erased = shown.folder.map(|folder| folder.path);
    if erased.as_deref() != folder {
        return Err(DeleteError::Changed);
    }
    let personas_dir = &core.dirs.personas_dir;
    let before = core.live.current();
    let mut marker = Marker {
        stage: Stage::Requested,
        folder: erased,
        root: named_roots(core, persona).into_iter().next_back(),
        error: None,
    };
    write_marker(personas_dir, id, &marker).map_err(DeleteError::Failed)?;
    // From here no route, task, mission, workflow or delegation finds the persona: what could
    // have started since the look above is looked for once more, then the engine lets go.
    let mut roster = (*before).clone();
    roster.remove(persona);
    core.live.set(Arc::new(roster));
    core.engine
        .set_personas(core.live.current().personas().map(Persona::id));
    let retired = match turn_running(core, persona).await {
        Ok(false) => match core.engine.retire_persona(id).await {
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
    marker.stage = Stage::Erasing;
    if let Err(error) = write_marker(personas_dir, id, &marker) {
        // The marker still says requested: the next start retires the persona again, which
        // changes nothing more, and goes on.
        tracing::warn!(persona = id, %error, "the deletion's progress was not recorded");
    }
    if let Some(service) = core.services.get(persona) {
        service.close_all().await;
    }
    Ok(Deleted {
        persona: id.to_owned(),
        state: "pending_restart",
        tasks,
        grants,
    })
}

/// The personas created, restored or deleted that the running host does not reflect yet, and the
/// built-in ones that can be restored.
pub(crate) fn changes(core: &HostCore) -> Vec<Change> {
    let personas_dir = &core.dirs.personas_dir;
    let deleted = markers(personas_dir);
    let mut found: Vec<Change> = deleted
        .iter()
        .map(|(id, marker)| {
            let (state, error) = match marker {
                Ok(marker) => match (marker.stage, &marker.error) {
                    (Stage::Erased, _) => ("deleted", None),
                    (_, None) => ("pending_restart", None),
                    (_, Some(error)) => ("failed", Some(error.clone())),
                },
                Err(error) => ("failed", Some(error.clone())),
            };
            Change {
                persona: id.clone(),
                builtin: Persona::conversational(id).is_some(),
                state,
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
        error: None,
    }));
    found
}

/// Brings back the built-in persona `id` with its default definition, from the next start.
///
/// # Errors
/// [`RestoreError`]; nothing has then changed.
pub(crate) async fn restore(core: &HostCore, id: &str) -> Result<(), RestoreError> {
    let _edits = core.edits.lock().await;
    let path = deletion_marker(&core.dirs.personas_dir, id);
    if Persona::conversational(id).is_none()
        || deletable(id).is_none()
        || std::fs::symlink_metadata(&path).is_err()
    {
        return Err(RestoreError::NotDeleted);
    }
    match read_marker(&path).map_err(RestoreError::Failed)?.stage {
        Stage::Erased => {
            std::fs::remove_file(&path).map_err(|e| RestoreError::Failed(e.to_string()))
        }
        Stage::Requested | Stage::Erasing => Err(RestoreError::Pending),
    }
}

/// Removes `path` if it is there: a file or a link itself, or a folder with what it holds. No
/// link is followed: `remove_dir_all` opens each folder without following one, and unlinks those
/// it meets.
fn erase(path: &Path) -> Result<(), String> {
    let result = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) => Err(error),
    };
    match result {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{}: {error}", path.display()))
        }
        _ => Ok(()),
    }
}

/// Erases the shipped skills in `<personas_dir>/<id>/.agents/skills`, then the folders above them
/// when nothing else is there: `personas_dir` may be a place of the owner's, whose other files
/// under that name are not the assistant's to erase. Nothing is reached through a link.
fn erase_skills(folder: &Path) -> Result<(), String> {
    let agents = folder.join(".agents");
    let plain = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    if !plain(folder) || !plain(&agents) {
        return Ok(());
    }
    erase(&agents.join("skills"))?;
    // Each fails, and stays, when it holds anything else.
    let _ = std::fs::remove_dir(&agents);
    let _ = std::fs::remove_dir(folder);
    Ok(())
}

/// Erases what `persona` holds outside the engine, its definition file last. Returns the folder
/// the owner agreed to erase when it is left in place after all, and why.
fn erase_data(
    dirs: &AssistantDirs,
    withnav: &[PathBuf],
    persona: &Persona,
    marker: &Marker,
) -> Result<Option<Kept>, String> {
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
    // The database first: a journal without its database is never read again, and is erased by the
    // next attempt if this one stops here.
    for suffix in ["", "-wal", "-shm", "-journal", ".instances"] {
        let mut path = database.clone().into_os_string();
        path.push(suffix);
        erase(Path::new(&path))?;
    }
    let mut kept = None;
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
            Ok(Some(folder)) if &folder.path == agreed => erase(&folder.path)?,
            Ok(Some(folder)) => {
                kept = Some(Kept {
                    path: folder.path,
                    code: "moved",
                    detail: "it is not the folder you agreed to erase".into(),
                });
            }
            Ok(None) => {}
            Err(why) => kept = Some(why),
        }
    }
    erase_skills(&dirs.personas_dir.join(id))?;
    erase(&definition_file(&dirs.personas_dir, persona))?;
    Ok(kept)
}

/// Finishes one deletion and says how it ended.
async fn finish(
    dirs: &AssistantDirs,
    engine: &Engine,
    persona: &Persona,
    mut marker: Marker,
) -> Result<String, String> {
    let id = persona.id();
    let path = deletion_marker(&dirs.personas_dir, id);
    if marker.stage == Stage::Requested {
        match engine.retire_persona(id).await.map_err(|e| e.to_string())? {
            PersonaRetired::Done { .. } => {
                marker.stage = Stage::Erasing;
                write_marker(&dirs.personas_dir, id, &marker)?;
            }
            PersonaRetired::InUse(found) => {
                let causes: Vec<_> = engine_blockers(&found).iter().map(|b| b.code).collect();
                erase(&path)?;
                return Ok(format!(
                    "the deletion of {id} was interrupted before anything was erased and is \
                     withdrawn: something depends on it ({})",
                    causes.join(", ")
                ));
            }
        }
    }
    let kept = {
        let (dirs, persona, marker) = (dirs.clone(), persona.clone(), marker.clone());
        tokio::task::spawn_blocking(move || {
            erase_data(&dirs, &crate::dirs::withnav_dirs(), &persona, &marker)
        })
        .await
        .map_err(|e| e.to_string())??
    };
    engine
        .forget_retired_persona(id)
        .await
        .map_err(|e| e.to_string())?;
    if Persona::conversational(id).is_some() {
        write_marker(
            &dirs.personas_dir,
            id,
            &Marker {
                stage: Stage::Erased,
                folder: None,
                root: None,
                error: None,
            },
        )?;
    } else {
        erase(&path)?;
    }
    Ok(match kept {
        None => format!("deleted {id}: its conversations, memory and files are erased"),
        Some(kept) => format!(
            "deleted {id}: its conversations and memory are erased; {} was left in place ({})",
            kept.path.display(),
            kept.detail
        ),
    })
}

/// Erases what the personas deleted before this start left, and returns one line per deletion.
/// Call it once `engine` is open and before any persona is served: nothing else then has their
/// databases open. One that fails is recorded for the owner and tried again at the next start;
/// its persona is not served meanwhile.
pub async fn finish_deletions(dirs: &AssistantDirs, engine: &Engine) -> Vec<String> {
    let mut lines = Vec::new();
    for (id, marker) in markers(&dirs.personas_dir) {
        let Some(persona) = deletable(&id) else {
            continue;
        };
        let marker = match marker {
            Ok(marker) if marker.stage == Stage::Erased => continue,
            Ok(marker) => marker,
            Err(error) => {
                lines.push(format!("the deletion of {id} cannot be read: {error}"));
                continue;
            }
        };
        match finish(dirs, engine, &persona, marker.clone()).await {
            Ok(line) => lines.push(line),
            Err(error) => {
                lines.push(format!(
                    "the deletion of {id} is not finished ({error}); the next start tries again"
                ));
                // Read again: the attempt may have moved on before it failed.
                let path = deletion_marker(&dirs.personas_dir, &id);
                let failed = Marker {
                    error: Some(error),
                    ..read_marker(&path).unwrap_or(marker)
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
