//! Pausing a persona, and deleting one with everything it holds.
//!
//! A deletion ([`delete`]) first has the engine let the persona go: its open tasks to the owner,
//! its rights revoked, and a record of what is to be erased, in one transaction. [`erase`] then
//! removes what it holds and drops that record. A start finishes every deletion still recorded,
//! before it serves a persona ([`finish_deletions`]). The marker `<personas_dir>/<id>.deleted`
//! keeps a persona from being served, and a built-in one from being written again.

use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use assistant_engine::{Engine, PersonaRetired, PersonaUse};
use serde::{Deserialize, Serialize};
use withnav_harness::permission::rules::{RuleFilter, RuleScope};
use withnav_harness::permission::store::PermissionStore;

use crate::dirs::AssistantDirs;
use crate::persona_host::HostCore;
use crate::personas::{Persona, Roster, definition_file, deletion_marker};
use crate::shipped_skills::SHELL_SKILLS;

/// Why nothing written to a paused persona is delivered.
pub(crate) const PAUSED: &str = "this persona is paused: resume it in Personas to write to it";

/// `<personas_dir>/<id>.deleted`.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Marker {
    /// A built-in persona this home never had: offered to be added, not to be restored.
    #[serde(default)]
    never: bool,
    /// Why the last attempt to erase stopped.
    #[serde(default)]
    error: Option<String>,
}

/// A persona's own folder as the owner is shown it before it is erased.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Folder {
    pub path: PathBuf,
    pub files: u64,
    pub bytes: u64,
    /// Symbolic links in it: the links go, what they point to stays.
    pub links: u64,
}

/// Something that is not erased, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Kept {
    pub path: PathBuf,
    /// `elsewhere`, `moved`, `mount`, `overlap`, `unreadable` or `foreign`.
    pub code: &'static str,
    pub detail: String,
}

impl Kept {
    fn new(path: &Path, code: &'static str, detail: impl ToString) -> Self {
        Self {
            path: path.to_path_buf(),
            code,
            detail: detail.to_string(),
        }
    }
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
        let never = Marker {
            never: true,
            error: None,
        };
        write_marker(dirs, id, &never)?;
    }
    Ok(())
}

fn is_there(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn history(dirs: &AssistantDirs, id: &str) -> PathBuf {
    dirs.data_dir.join("personas").join(format!("{id}.db"))
}

fn read_marker(dirs: &AssistantDirs, id: &str) -> Marker {
    std::fs::read(deletion_marker(&dirs.personas_dir, id))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_marker(dirs: &AssistantDirs, id: &str, marker: &Marker) -> Result<(), String> {
    let path = deletion_marker(&dirs.personas_dir, id);
    let bytes = serde_json::to_vec_pretty(marker).map_err(|e| e.to_string())?;
    crate::private_file::write_atomically(&path, &bytes)
        .map_err(|e| format!("{}: {e}", path.display()))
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
    /// (deleted, its data not all erased yet), `failed` (erasing stopped, tried again at the next
    /// start), `deleted` (a built-in persona that can be restored) or `available` (one this home
    /// never had).
    pub state: &'static str,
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

/// Every folder a persona works in, resolved: the one its definition names and the one it runs in.
fn working_folders(core: &HostCore) -> Vec<(Persona, PathBuf)> {
    let live = core.live.current();
    live.personas()
        .flat_map(|persona| {
            let named = live.definition(persona).and_then(|d| d.root.clone());
            named
                .into_iter()
                .chain(core.root(persona))
                .map(move |root| (persona.clone(), resolved(&root)))
        })
        .collect()
}

fn resolved(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Everything under `folder`, itself included and each folder before its content, without
/// following a link.
fn walk(folder: &Path) -> std::io::Result<Vec<(PathBuf, Metadata)>> {
    let mut found = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(path) = pending.pop() {
        let meta = std::fs::symlink_metadata(&path)?;
        if meta.is_dir() {
            for entry in std::fs::read_dir(&path)? {
                pending.push(entry?.path());
            }
        }
        found.push((path, meta));
    }
    Ok(found)
}

/// The persona's own folder, `<persona_roots>/<id>`, when deleting it erases it; `Ok(None)` when
/// there is none. A folder the owner chose is never erased: one he moved the personas' folders
/// to, or one a persona was told to work in. Nor is one that holds a Git checkout, or that another
/// disk is mounted in or on: a removal would empty it.
fn own_folder(
    dirs: &AssistantDirs,
    persona: &Persona,
    working: &[(Persona, PathBuf)],
) -> Result<Option<Folder>, Kept> {
    let own = dirs.persona_roots.join(persona.id());
    let keep = |code, detail: String| Err(Kept::new(&own, code, detail));
    let entries = match walk(&own) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return keep("unreadable", error.to_string()),
    };
    let settings = std::fs::read(dirs.config_dir.join(crate::dirs::SETTINGS_FILE));
    if settings.is_ok_and(|bytes| {
        serde_json::from_slice::<serde_json::Value>(&bytes)
            .is_ok_and(|settings| !settings["persona_roots"].is_null())
    }) {
        return keep(
            "moved",
            "bosco.json moves the personas' folders to a place of yours".into(),
        );
    }
    let real = resolved(&own);
    if let Some((_, root)) = working.iter().find(|(other, root)| {
        (other != persona || *root != real) && (root.starts_with(&real) || real.starts_with(root))
    }) {
        return keep(
            "overlap",
            format!("it overlaps the working folder {}", root.display()),
        );
    }
    #[cfg(unix)] // Windows builds this crate too.
    let disk = match std::fs::metadata(&dirs.persona_roots) {
        Ok(roots) => std::os::unix::fs::MetadataExt::dev(&roots),
        Err(error) => return keep("unreadable", error.to_string()),
    };
    let mut found = Folder {
        path: own.clone(),
        files: 0,
        bytes: 0,
        links: 0,
    };
    for (path, meta) in entries {
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::dev(&meta) != disk {
            return keep("mount", format!("{} is on another disk", path.display()));
        }
        if path.file_name().is_some_and(|name| name == ".git") {
            return keep("overlap", format!("{} is a Git checkout", path.display()));
        }
        if meta.is_symlink() {
            found.links += 1;
        } else if !meta.is_dir() {
            found.files += 1;
            found.bytes += meta.len();
        }
    }
    Ok(Some(found))
}

/// `<personas_dir>/<id>`, where Bosco writes the skills it ships for the persona: whether it holds
/// anything else, which is the owner's and stays. With `remove`, takes out the skills still as
/// shipped, then the folders left empty.
fn sweep_skills(folder: &Path, remove: bool) -> std::io::Result<bool> {
    let entries = match walk(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let skills = folder.join(".agents").join("skills");
    let shipped = |path: &Path| {
        SHELL_SKILLS.iter().any(|(name, text)| {
            path == skills.join(name).join("SKILL.md")
                && std::fs::read_to_string(path).is_ok_and(|found| found == *text)
        })
    };
    let mut more = false;
    for (path, meta) in entries.iter().rev() {
        if meta.is_dir() {
            if remove {
                // Refused while it holds anything.
                let _ = std::fs::remove_dir(path);
            }
        } else if meta.is_file() && shipped(path) {
            if remove {
                std::fs::remove_file(path)?;
            }
        } else {
            more = true;
        }
    }
    Ok(more)
}

/// The conversations of the database `path`, subagents' included, and how many the owner sees.
fn conversations(path: &Path) -> Result<(Vec<String>, u64), String> {
    if !path.is_file() {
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
        let own = resolved(&core.dirs.persona_roots.join(id));
        let working = working_folders(&core);
        let mut kept: Vec<Kept> = Vec::new();
        for (_, root) in working
            .iter()
            .filter(|(of, root)| *of == persona && *root != own)
        {
            if !kept.iter().any(|k| &k.path == root) {
                kept.push(Kept::new(root, "elsewhere", "you chose this folder"));
            }
        }
        let skills = core.dirs.personas_dir.join(id);
        if sweep_skills(&skills, false).map_err(|e| failed(e.to_string()))? {
            kept.push(Kept::new(
                &skills,
                "foreign",
                "it holds more than the skills Bosco installed",
            ));
        }
        let folder = own_folder(&core.dirs, &persona, &working).unwrap_or_else(|why| {
            kept.push(why);
            None
        });
        Ok(DeletionView {
            persona: id.to_owned(),
            builtin: Persona::conversational(id).is_some(),
            conversations,
            folder,
            kept,
            open_tasks: used.open_tasks,
            blockers,
        })
    })
    .await
    .map_err(|error| DeleteError::Failed(error.to_string()))?
}

/// Deletes `persona` and everything it holds, `confirm` being its id as the owner typed it and
/// `folder` the folder he was shown as erased. Run it to its end: dropped half-way, the next
/// start completes it.
///
/// # Errors
/// A refusal ([`DeleteError`]); nothing has then changed.
pub(crate) async fn delete(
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
    let agreed = shown.folder.map(|folder| folder.path);
    if agreed.as_deref() != folder {
        return Err(DeleteError::Changed);
    }
    let agreed = agreed.map_or_else(String::new, |path| path.to_string_lossy().into_owned());
    // From here no route, task, mission, workflow or delegation finds the persona: what could
    // have started since the look above is looked for once more, then the engine lets go.
    let before = core.live.current();
    let mut roster = (*before).clone();
    roster.remove(persona);
    core.live.set(Arc::new(roster));
    core.engine
        .set_personas(core.live.current().personas().map(Persona::id));
    let retired = match turn_running(core, persona).await {
        Ok(false) => match core.engine.retire_persona(id, &agreed).await {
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
    let (tasks, grants) = retired.inspect_err(|_| {
        core.live.set(Arc::clone(&before));
        core.engine.set_personas(before.personas().map(Persona::id));
    })?;
    core.retire(persona).await;
    let erased = erase(&core.dirs, &core.engine, persona, &agreed).await;
    Ok(Deleted {
        persona: id.to_owned(),
        state: if erased.is_ok() { "deleted" } else { "failed" },
        tasks,
        grants,
    })
}

/// Erases what the retired `persona` holds outside the engine, then has the engine forget it;
/// `folder` is the one the owner agreed to erase, or empty. Every step may be done again: a start
/// repeats a deletion that was cut short, or that failed for the reason its marker keeps.
async fn erase(
    dirs: &AssistantDirs,
    engine: &Engine,
    persona: &Persona,
    folder: &str,
) -> Result<(), String> {
    let id = persona.id();
    let erased = async {
        // First: no start serves the persona from here on.
        write_marker(dirs, id, &Marker::default())?;
        let (home, of, folder) = (dirs.clone(), persona.clone(), PathBuf::from(folder));
        tokio::task::spawn_blocking(move || erase_files(&home, &of, &folder))
            .await
            .map_err(|e| e.to_string())??;
        // A persona made later under this id must not start with this one's model.
        let state = engine.admin_state().map_err(|e| e.to_string())?;
        if state.agents.iter().any(|assignment| assignment.role == id) {
            engine
                .remove_agent_assignment(id)
                .await
                .map_err(|e| e.to_string())?;
        }
        // A built-in persona keeps its marker, or the next start would write it again.
        if Persona::conversational(id).is_none() {
            let marker = deletion_marker(&dirs.personas_dir, id);
            gone(&marker, std::fs::remove_file(&marker))?;
        }
        engine
            .forget_retired_persona(id)
            .await
            .map_err(|e| e.to_string())
    }
    .await;
    if let Err(error) = &erased {
        tracing::warn!(persona = id, %error, "the deletion is not finished");
        let failed = Marker {
            never: false,
            error: Some(error.clone()),
        };
        if let Err(error) = write_marker(dirs, id, &failed) {
            tracing::error!(persona = id, %error, "a failed deletion was not recorded");
        }
    }
    erased
}

/// The conversations, permission rules, own folder, skills and definition of `persona`.
fn erase_files(dirs: &AssistantDirs, persona: &Persona, folder: &Path) -> Result<(), String> {
    let id = persona.id();
    let database = history(dirs, id);
    // The rules first: a conversation's own are found through the database, which goes next.
    forget_rules(dirs, id, &database)?;
    for suffix in ["", "-wal", "-shm", "-journal", ".instances"] {
        let mut path = database.clone().into_os_string();
        path.push(suffix);
        let path = PathBuf::from(path);
        let removed = if suffix == ".instances" {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        gone(&path, removed)?;
    }
    // Only the folder the owner was shown. A link is removed, never what it points to.
    let own = dirs.persona_roots.join(id);
    if folder == own {
        gone(&own, std::fs::remove_dir_all(&own))?;
    }
    let skills = dirs.personas_dir.join(id);
    sweep_skills(&skills, true).map_err(|e| format!("{}: {e}", skills.display()))?;
    let definition = definition_file(&dirs.personas_dir, persona);
    gone(&definition, std::fs::remove_file(&definition))
}

/// The persona's standing rules, and what its conversations decided.
fn forget_rules(dirs: &AssistantDirs, id: &str, database: &Path) -> Result<(), String> {
    let rules = PermissionStore::open(&dirs.data_dir).map_err(|e| e.to_string())?;
    for session in conversations(database)?.0 {
        rules.forget_session(&session).map_err(|e| e.to_string())?;
    }
    for rule in rules
        .list(&RuleFilter::default())
        .map_err(|e| e.to_string())?
    {
        if matches!(&rule.scope,
            RuleScope::Agent(agent) | RuleScope::AgentInWorkspace { agent, .. } if agent == id)
        {
            rules.revoke(rule.id).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// What a removal left, one that found nothing left being done.
fn gone(path: &Path, removed: std::io::Result<()>) -> Result<(), String> {
    match removed {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{}: {error}", path.display()))
        }
        _ => Ok(()),
    }
}

/// The personas created, restored or deleted that the running host does not reflect yet, and the
/// built-in personas that can be restored or added.
pub(crate) fn changes(core: &HostCore) -> Result<Vec<Change>, String> {
    let dirs = &core.dirs;
    let change = |id: &str, state, error| Change {
        persona: id.to_owned(),
        builtin: Persona::conversational(id).is_some(),
        state,
        error,
    };
    let unfinished = core.engine.persona_deletions().map_err(|e| e.to_string())?;
    let marked = |id: &str| is_there(&deletion_marker(&dirs.personas_dir, id));
    let mut found: Vec<Change> = unfinished
        .keys()
        .map(|id| match read_marker(dirs, id).error {
            Some(error) => change(id, "failed", Some(error)),
            None => change(id, "erasing", None),
        })
        .collect();
    for persona in crate::personas::CONVERSATIONAL {
        let id = persona.id();
        if marked(id) && !unfinished.contains_key(id) {
            let never = read_marker(dirs, id).never;
            let state = if never { "available" } else { "deleted" };
            found.push(change(id, state, None));
        }
    }
    let live = core.live.current();
    let mut created: Vec<String> = std::fs::read_dir(&dirs.personas_dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter_map(|name| Some(name.strip_suffix(".md")?.to_owned()))
        .filter(|id| Persona::custom(id).is_ok())
        // A built-in persona whose marker was taken away is written at the next start.
        .chain(crate::personas::CONVERSATIONAL.map(|persona| persona.id().to_owned()))
        .filter(|id| live.persona(id).is_none() && !marked(id) && !unfinished.contains_key(id))
        .collect();
    created.sort();
    created.dedup();
    found.extend(created.iter().map(|id| change(id, "created", None)));
    Ok(found)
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
    let marker = deletion_marker(&core.dirs.personas_dir, id);
    let Some(persona) = Persona::conversational(id).filter(|_| is_there(&marker)) else {
        return Err(RestoreError::NotDeleted);
    };
    let failed = |error: String| RestoreError::Failed(error);
    let unfinished = core.engine.persona_deletions();
    if unfinished
        .map_err(|e| failed(e.to_string()))?
        .contains_key(id)
    {
        return Err(RestoreError::Pending);
    }
    gone(&marker, std::fs::remove_file(&marker)).map_err(failed)?;
    serve_again(core, &persona).map_err(failed)
}

/// Finishes the deletions cut short before this start, and returns one line per deletion. Call it
/// once `engine` is open and before any persona is served: nothing else then has their databases
/// open. One that fails again is tried at the next start.
pub async fn finish_deletions(dirs: &AssistantDirs, engine: &Engine) -> Vec<String> {
    let records = match engine.persona_deletions() {
        Ok(records) if records.is_empty() => return Vec::new(),
        Ok(records) => records,
        Err(error) => return vec![format!("the deletions cannot be read: {error}")],
    };
    // Forgetting a persona's model needs the administration the host gives the engine later.
    let roster = match Roster::load(&dirs.personas_dir) {
        Ok(roster) => roster,
        Err(error) => return vec![format!("the deletions are not finished: {error}")],
    };
    engine.set_admin_environment(Arc::new(crate::admin::HostAdmin::new(
        dirs.config_dir.clone(),
        dirs.models_path(),
        dirs.personas_dir.clone(),
        roster,
        Default::default(),
    )));
    let mut lines = Vec::new();
    for (id, folder) in records {
        let Some(persona) = Persona::conversational(&id).or_else(|| Persona::custom(&id).ok())
        else {
            continue;
        };
        lines.push(match erase(dirs, engine, &persona, &folder).await {
            Ok(()) => format!("deleted {id}: its conversations and files are erased"),
            Err(error) => {
                format!(
                    "the deletion of {id} is not finished ({error}); the next start tries again"
                )
            }
        });
    }
    lines
}

#[cfg(test)]
#[path = "persona_lifecycle_tests.rs"]
mod tests;
