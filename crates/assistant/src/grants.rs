//! The assistant's host tool gate: every action of a persona's session (a dispatch, a skill
//! read, a question to the owner, a saved rule) is checked against the persona's grants as they
//! are at that moment, by their exact wire names. The harness consults the gate under every
//! decision; the service's tool ceiling still decides what is offered to the model.
//!
//! A grant never installs a tool nor answers a permission question: it only lets a call the
//! harness would run anyway go on. A file tool (`read`, `grep`, `glob`, `write`, `edit`) is
//! checked on the target the harness bound it to as well ([`Confinement`]): never a protected
//! folder or a credential, inside the persona's root, or outside it only in the owner's own
//! conversation, where the harness's decision (a rule, the permission flow, the owner's card)
//! still applies.
//!
//! A task turn (a delegation, a task of the board, a scheduled one) is a conversation with nobody
//! there, whoever started it: it is registered when opened ([`Confinement::open_task`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use assistant_core::confinement;
use assistant_engine::{AttemptCallOutcome, DelegationEnd, Engine};
use withnav_harness::agent::host::{
    Finding, GatePoint, GateQuery, GateVerdict, Refusal, RefusedBy, SuppliedRequest, ToolCeiling,
    ToolGate,
};
use withnav_harness::error::ToolError;
use withnav_harness::permission::floor::{self, FloorContext};
use withnav_harness::tools::{ToolResult, ToolStatus, path_key};

use withnav_harness::tools::secret::REQUEST_SECRET_TOOL;

use crate::personas::{FILE_TOOLS, OUTSIDE_TOOLS, Persona};

/// Where a persona's grants are read: native tool names and MCP wire names
/// (`mcp__<server>__<tool>`), exactly as the model calls them. Read at every check, so a
/// revocation reaches the persona's next action.
pub trait PersonaGrants: Send + Sync + std::fmt::Debug {
    /// The persona's grants now; an error refuses every action of the persona.
    fn granted(&self, persona: &Persona) -> Result<BTreeSet<String>, String>;

    /// The MCP servers the persona is granted whole now: every tool of theirs is granted, the
    /// ones they add later included. None unless a reader says so.
    fn whole_servers(&self, _persona: &Persona) -> Result<BTreeSet<String>, String> {
        Ok(BTreeSet::new())
    }
}

/// Where one persona's file tools may act: its root and the folders no file tool may touch (the
/// assistant's configuration, definitions and data, WithNav's, earlier assistant folders), and
/// which of its conversations are task turns. Paths are resolved once, when the service is
/// composed.
#[derive(Debug)]
pub struct Confinement {
    /// The root as the persona's sessions are given it: relative paths are anchored there.
    root: PathBuf,
    /// The root with every link resolved, as the harness resolves its targets.
    canonical_root: PathBuf,
    /// [`Self::canonical_root`] as a comparison key ([`path_key`]).
    root_key: PathBuf,
    /// Every protected folder as written and as resolved, as comparison keys.
    protected: Vec<PathBuf>,
    /// The task turns, by session. While one runs, it holds the shell and `fetch` its persona is
    /// granted, and what was refused to it or ran on its own is kept for its task. `None` once it
    /// is over: the conversation stays one nobody attends, with no shell. Kept for the process's
    /// life, so it never gains the owner's presence later.
    tasks: Arc<std::sync::Mutex<BTreeMap<String, Option<Work>>>>,
    attempts: Arc<std::sync::RwLock<BTreeMap<String, Attempt>>>,
}

#[derive(Clone)]
struct Attempt {
    engine: Engine,
    task: String,
    generation: u64,
    pending: Arc<std::sync::Mutex<BTreeMap<String, bool>>>,
    journal_failed: Arc<std::sync::atomic::AtomicBool>,
}

impl std::fmt::Debug for Attempt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Attempt")
            .field("task", &self.task)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

/// The calls refused to one task turn before the next one ends it.
const MAX_REFUSALS: usize = 3;
/// What a persona starts its answer with when the refusals leave it no way to do the job.
const CANNOT_GO_ON: &str = "BLOQUÉ";
/// The most characters of a blocked task's reason, and of a command kept as evidence.
const MAX_REASON: usize = 2000;
const MAX_COMMAND: usize = 200;
/// The most characters of one command in a blocked task's reason.
const MAX_SHOWN: usize = 80;

/// One call a task turn was refused: the command or address when it has one, and
/// why, in the owner's words.
#[derive(Debug)]
struct Refused {
    tool: String,
    what: Option<String>,
    why: String,
}

/// What a task turn is opened with.
#[derive(Debug, Default)]
pub(crate) struct Opening {
    /// What the permission flow judges the turn's calls against, if it has one.
    pub request: Option<SuppliedRequest>,
    /// Started by the schedule, not by an act of someone now.
    pub scheduled: bool,
}

/// What one task turn was refused and did on its own.
#[derive(Debug, Default)]
struct Work {
    opening: Opening,
    /// The MCP calls on their way, by call id: the tool and its arguments.
    sent: BTreeMap<String, (String, serde_json::Value)>,
    /// Those that may have acted and got no answer: never sent again in this turn.
    unanswered: Vec<(String, serde_json::Value)>,
    refused: Vec<Refused>,
    /// A call was refused and nothing has succeeded since.
    stuck: bool,
    /// The shell and fetch calls being run, by call id, as written.
    running: BTreeMap<String, String>,
    /// Those that ran: the call, its outcome, what let it run.
    ran: Vec<(String, String, String)>,
}

impl Work {
    /// Whether the turn may act outside with nobody there: it holds the shell and `fetch` its
    /// persona is granted, and its request lets a call that acts leave without a rule. The owner
    /// has not agreed to it for a scheduled task (2026-12-27): `true` here once he has.
    fn acts_outside(&self) -> bool {
        !self.opening.scheduled
    }
}

/// What a task conversation is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Task {
    /// Its turn runs with what its persona is granted, the shell and `fetch` included.
    Running,
    /// Its turn runs and may not act outside ([`Work::acts_outside`]).
    Homebound,
    Over,
}

/// What the decision would really accept after `by`. Nothing here may promise a way the judge
/// cannot verify, nor suggest reaching the same effect in pieces.
fn accepted(by: &RefusedBy) -> &'static str {
    match by {
        RefusedBy::Rule(_) => "what the rule does not forbid",
        RefusedBy::NoJudge | RefusedBy::UnreadableRules => "your file tools inside your folder",
        _ => "reading or listing, or a change that deletes and overwrites nothing",
    }
}

/// The command or address a call names.
fn command_of(args: &serde_json::Value) -> Option<&str> {
    ["command", "url"]
        .iter()
        .find_map(|key| args.get(*key)?.as_str())
}

/// What the model reads for a refusal, and the reason the owner reads.
fn words(by: &RefusedBy) -> (String, String) {
    let (by_what, why, owner) = match by {
        RefusedBy::Rule(rule) => (
            "the owner's written rule",
            format!("the rule `{rule}` forbids it"),
            format!("votre règle « {rule} » l'interdit"),
        ),
        RefusedBy::Credential => (
            "the fixed floor",
            "it touches a credential".to_owned(),
            "il touche un identifiant ou un secret".to_owned(),
        ),
        RefusedBy::Floor => (
            "the fixed floor",
            "it names a file that cannot be checked, or one of Bosco's own".to_owned(),
            "il vise un fichier invérifiable ou un fichier de Bosco".to_owned(),
        ),
        RefusedBy::Loop => (
            "the loop check",
            "the same call was made several times in a row".to_owned(),
            "le même appel a été répété".to_owned(),
        ),
        RefusedBy::UnreadableRules => (
            "the permission rules",
            "the written rules could not be read, so nothing that needs them runs".to_owned(),
            "les règles de permission sont illisibles".to_owned(),
        ),
        RefusedBy::NoJudge => (
            "no judge available",
            "no written rule lets it run and no decision model judged it (none is set, it failed, or the persona keeps to its own model); \
             the owner sets it in Administration > Rôles > « Décision »"
                .to_owned(),
            "aucune règle ne l'autorise et aucun modèle de décision ne l'a jugé (aucun réglé, il a \
             échoué, ou le persona n'utilise que son modèle) : réglez-le dans Administration > Rôles > « Décision »"
                .to_owned(),
        ),
        RefusedBy::Judgement(findings) => {
            let (why, owner): (Vec<_>, Vec<_>) = findings
                .iter()
                .map(|finding| match finding {
                    Finding::Credential => (
                        "it touches a credential",
                        "il touche un identifiant ou un secret",
                    ),
                    Finding::ExternalEffect => (
                        "it acts outside this machine or sends information out",
                        "il agit à l'extérieur ou y envoie des informations",
                    ),
                    Finding::NotRecoverable => (
                        "it is not shown to be recoverable: it may delete or change something \
                         with no copy",
                        "il peut effacer ou changer quelque chose sans copie",
                    ),
                    Finding::BeyondRequest => (
                        "it goes beyond what the goal asks",
                        "il va au-delà de l'objectif",
                    ),
                })
                .unzip();
            let or = |list: Vec<&str>, none: &str| match list.is_empty() {
                true => none.to_owned(),
                false => list.join("; "),
            };
            (
                "the judgement of the permission flow",
                or(why, "it was not judged safe to run without the owner"),
                or(owner, "il n'a pas été jugé sûr sans vous"),
            )
        }
    };
    (format!("Refused, not run: {by_what}. Why: {why}."), owner)
}

// Fetch reaches external servers even with GET; only established local reads are safe.
const READ_ONLY: &[&str] = &[
    "read",
    "grep",
    "glob",
    "skill",
    "tasks_read",
    "workflows_read",
    "runs_read",
    "cards_read",
    "timers_read",
    "workflow_search",
];

// The gate must observe commit before it returns. Use the existing engine writer even on a
// single-threaded host runtime, where blocking on a spawned runtime task would deadlock.
fn journal<T: Send + 'static>(future: impl Future<Output = T> + Send + 'static) -> Option<T> {
    let runtime = tokio::runtime::Handle::try_current().ok()?;
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .spawn(move || {
            let _ = send.send(runtime.block_on(future));
        })
        .ok()?;
    receive.recv_timeout(std::time::Duration::from_secs(2)).ok()
}

impl Confinement {
    pub(crate) fn track_attempt(
        &self,
        session: String,
        engine: Engine,
        task: String,
        generation: u64,
    ) {
        // A timed-out waiter can leave its harness turn running. Keep the binding so a
        // late dispatch still hits the durable lock fence instead of acting as an owner call.
        self.attempts
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                session,
                Attempt {
                    engine,
                    task,
                    generation,
                    pending: Arc::default(),
                    journal_failed: Arc::default(),
                },
            );
    }

    /// `root` must exist; `protected` are the folders no file tool may touch, as configured.
    /// Paths are resolved and compared the way the harness resolves and compares its targets
    /// (on Windows: verbatim prefix dropped, case folded).
    pub fn new(root: &Path, protected: &[PathBuf]) -> std::io::Result<Self> {
        let cx = FloorContext::default();
        let canonical_root = floor::resolve_path(&root.to_string_lossy(), &cx)
            .filter(|resolved| resolved.is_dir())
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("{} cannot be resolved to a folder", root.display()),
                )
            })?;
        let mut spellings = Vec::new();
        for dir in protected {
            spellings.push(path_key(dir));
            if let Some(resolved) = floor::resolve_path(&dir.to_string_lossy(), &cx) {
                spellings.push(path_key(&resolved));
            }
        }
        spellings.sort();
        spellings.dedup();
        Ok(Self {
            root: root.to_path_buf(),
            root_key: path_key(&canonical_root),
            canonical_root,
            protected: spellings,
            tasks: Default::default(),
            attempts: Default::default(),
        })
    }

    /// Registers `session` as a task turn before its first prompt: nobody answers it.
    pub(crate) fn open_task(&self, session: &str, opening: Opening) {
        let work = Work {
            opening,
            ..Work::default()
        };
        self.tasks().insert(session.to_owned(), Some(work));
    }

    /// What `session` is as a task conversation; `None` when it is none.
    fn task(&self, session: &str) -> Option<Task> {
        self.tasks().get(session).map(|turn| match turn {
            None => Task::Over,
            Some(work) if work.acts_outside() => Task::Running,
            Some(_) => Task::Homebound,
        })
    }

    /// Shares what `former` knows of its sessions: the persona's folder moved, and a task
    /// conversation stays one, bound to its lock.
    pub(crate) fn keep_sessions_of(&mut self, former: &Confinement) {
        self.tasks = Arc::clone(&former.tasks);
        self.attempts = Arc::clone(&former.attempts);
    }

    fn tasks(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Option<Work>>> {
        self.tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// How the task of `session`'s turn ends, given how the turn did. What ran on its own and
    /// what was refused join the evidence, secrets hidden by `hide`. A turn that had a refusal
    /// is blocked when it stopped on a card, says it cannot go on, or got nothing done since;
    /// otherwise whether what it did replaces the refused call is not knowable, and the answer
    /// itself lists the refusals.
    pub(crate) fn settle(
        &self,
        session: &str,
        persona: &str,
        end: DelegationEnd,
        hide: &dyn Fn(&str) -> String,
    ) -> DelegationEnd {
        // The turn is over: the conversation holds no shell any more.
        let Some(mut work) = self.tasks().get_mut(session).and_then(Option::take) else {
            return end;
        };
        // A call still running when the turn ended may or may not have acted.
        for call in std::mem::take(&mut work.running).into_values() {
            work.ran
                .push((call, "résultat inconnu".to_owned(), String::new()));
        }
        let mut lines: Vec<String> = work
            .ran
            .iter()
            .map(|(call, outcome, by)| {
                let call: String = hide(call).chars().take(MAX_COMMAND).collect();
                format!("lancé : {call} → {outcome}{by}")
            })
            .collect();
        let shown = |text: &str| -> String { hide(text).chars().take(MAX_SHOWN).collect() };
        let refused: Vec<String> = work
            .refused
            .iter()
            .map(|call| match &call.what {
                Some(what) => format!("{} : {} ({})", call.tool, shown(what), call.why),
                None => format!("{} : {}", call.tool, call.why),
            })
            .collect();
        let done: Vec<String> = work
            .ran
            .iter()
            .map(|(call, outcome, _)| format!("{} ({outcome})", shown(call)))
            .collect();
        let done = match done.is_empty() {
            true => "aucune commande".to_owned(),
            false => done.join(" ; "),
        };
        // Written by the model, so offered to be read, never as something to run blindly.
        let mut his: Vec<String> = work
            .refused
            .iter()
            .filter_map(|call| call.what.as_deref().map(shown))
            .collect();
        his.dedup();
        let his = match his.is_empty() {
            true => String::new(),
            false => format!(
                ". Si vous voulez ces actions, relisez-les et lancez-les vous-même : {}",
                his.join(" ; ")
            ),
        };
        lines.extend(refused.iter().map(|line| format!("refusé : {line}")));
        let listed = refused.join(" ; ");
        let blocked = |said: &str, evidence| {
            let said = match said.is_empty() {
                true => String::new(),
                false => {
                    let said: String = hide(said).chars().take(MAX_REASON / 4).collect();
                    format!(". Ensuite : {said}")
                }
            };
            DelegationEnd::Blocked {
                reason: format!(
                    "{persona} n'a pas pu continuer sans vous. Fait : {done}. Refusé : {listed}{his}{said}"
                )
                .chars()
                .take(MAX_REASON)
                .collect(),
                evidence,
            }
        };
        match end {
            DelegationEnd::Done {
                answer,
                mut evidence,
            } => {
                evidence.extend(lines);
                let said = answer.trim().strip_prefix(CANNOT_GO_ON);
                if refused.is_empty() {
                    DelegationEnd::Done { answer, evidence }
                } else if said.is_some() || work.stuck || refused.len() > MAX_REFUSALS {
                    let said = said.unwrap_or(&answer).trim_start_matches([' ', ':']);
                    blocked(said, evidence)
                } else {
                    let answer = format!("{answer}\n\nRefusé pendant ce travail : {listed}");
                    DelegationEnd::Done { answer, evidence }
                }
            }
            // What the turn stopped on is still said, after what was refused before it.
            DelegationEnd::Blocked {
                reason,
                mut evidence,
            } => {
                evidence.extend(lines);
                if refused.is_empty() {
                    DelegationEnd::Blocked { reason, evidence }
                } else {
                    blocked(&reason, evidence)
                }
            }
            DelegationEnd::Failed {
                reason,
                mut evidence,
            } => {
                evidence.extend(lines);
                // The refusals ended this turn; losing its last answer changes nothing to that.
                if refused.len() > MAX_REFUSALS {
                    blocked(&reason, evidence)
                } else {
                    DelegationEnd::Failed { reason, evidence }
                }
            }
            DelegationEnd::Cancelled {
                reason,
                mut evidence,
            } => {
                evidence.extend(lines);
                DelegationEnd::Cancelled { reason, evidence }
            }
        }
    }

    /// The root the persona works in, resolved.
    pub fn canonical_root(&self) -> &Path {
        &self.canonical_root
    }

    /// Why the file call in `query` may not go on, if it may not.
    fn refusal(&self, query: &GateQuery<'_>) -> Option<String> {
        self.file_refusal(query, self.task(query.session).is_none())
    }

    /// `attended` says whether the owner is there to be asked about a file outside the root.
    fn file_refusal(&self, query: &GateQuery<'_>, attended: bool) -> Option<String> {
        let writes = matches!(query.tool, "write" | "edit");
        let search = matches!(query.tool, "grep" | "glob");
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let spelled = match query.args.get("path").and_then(serde_json::Value::as_str) {
            Some(path) => path.to_owned(),
            None if search => self.root.to_string_lossy().into_owned(),
            None => return Some("it names no path".into()),
        };
        let requested = confinement::normalized(&match &home {
            Some(home) if spelled == "~" => home.clone(),
            Some(home) if spelled.starts_with("~/") => home.join(&spelled[2..]),
            _ => self.root.join(&spelled),
        });
        let cx = FloorContext {
            workspace: self.root.clone(),
            home,
            ..FloorContext::default()
        };
        let Some(target) = query.target else {
            if !writes
                && !search
                && floor::resolve_path(&spelled, &cx).is_some_and(|path| path.is_dir())
            {
                return Some(
                    "it names a folder, which read does not open: list it with glob".into(),
                );
            }
            return Some(
                "its path does not name one file or folder: it cannot be resolved, it is a \
                 folder, or a link in it leads nowhere"
                    .into(),
            );
        };
        // The harness binds a target only when the path, every link followed, names it; this
        // checks it again, so a host gate never trusts a target it cannot account for.
        match floor::resolve_path(&spelled, &cx) {
            Some(followed) if followed == target => {}
            _ => return Some("a link in its path leads somewhere else".into()),
        }
        // The entry the path names, its folders resolved and its last link kept: a write may
        // replace that entry, which lies elsewhere than both the spelling and the target when a
        // folder on the way is a link.
        let Some(entry) = floor::resolve_entry(&spelled, &cx) else {
            return Some("its path cannot be resolved".into());
        };
        let keys = [
            Path::new(&spelled),
            requested.as_path(),
            entry.as_path(),
            target,
        ]
        .map(path_key);
        for path in &keys {
            if floor::credential(path) {
                return Some("it names a credential".into());
            }
            if let Some(dir) = confinement::protected_by(path, &self.protected) {
                return Some(format!(
                    "{} belongs to Bosco or WithNav and no file tool may touch it",
                    dir.display()
                ));
            }
        }
        if search {
            if let Some(dir) = confinement::search_reaches(&path_key(target), &self.protected) {
                return Some(format!(
                    "the search would reach {}, which no file tool may touch",
                    dir.display()
                ));
            }
            if query.tool == "glob"
                && query
                    .args
                    .get("pattern")
                    .and_then(serde_json::Value::as_str)
                    .is_none_or(confinement::pattern_escapes)
            {
                return Some("its pattern must stay inside the folder it searches".into());
            }
        }
        if writes
            && keys
                .iter()
                .any(|path| confinement::names_discovery_folder(path))
        {
            return Some("skill and agent instruction folders are never written".into());
        }
        let confined = confinement::confined(&path_key(target), &self.root_key);
        // A write's lasting rule is saved only for a file in the root: the harness then proposes
        // the exact tool and file, scoped to the root, and no rule for the folder around it.
        if writes && query.point == GatePoint::SaveRule && !confined {
            return Some(
                "a write outside the persona's root can be allowed once only, never as a lasting \
                 rule"
                    .into(),
            );
        }
        if confined || attended {
            return None;
        }
        Some(format!(
            "{} is outside the persona's working folder and the owner is not here to allow it",
            target.display()
        ))
    }
}

/// A workflow's approved step is its grant, but not permission to escape its file root.
#[derive(Debug)]
pub(crate) struct WorkflowGate(pub Arc<Confinement>);

impl ToolGate for WorkflowGate {
    fn check(&self, query: &GateQuery<'_>) -> GateVerdict {
        if query.point != GatePoint::Offer
            && FILE_TOOLS.contains(&query.tool)
            && let Some(reason) = self.0.file_refusal(query, false)
        {
            return GateVerdict::Refuse(reason);
        }
        GateVerdict::Run
    }

    // Nobody is there to be asked: what would be a question is a refusal that says why.
    fn refused(
        &self,
        _session: &str,
        _tool: &str,
        _args: &serde_json::Value,
        refusal: &Refusal,
    ) -> Option<String> {
        Some(words(&refusal.by).0)
    }
}

/// The gate of one composition: the persona its sessions act for, where its grants are read
/// and where its file tools may act (none: every file call is refused), or none for the
/// tool-less profile, whose sessions may take no action at all.
#[derive(Debug)]
pub(crate) struct GrantGate {
    persona: Option<PersonaPolicy>,
}

/// The persona a gate acts for, where its grants are read and where its file tools may act.
#[derive(Debug)]
struct PersonaPolicy {
    persona: Persona,
    grants: Arc<dyn PersonaGrants>,
    files: Option<Arc<Confinement>>,
}

impl GrantGate {
    pub(crate) fn persona(
        persona: Persona,
        grants: Arc<dyn PersonaGrants>,
        files: Option<Arc<Confinement>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            persona: Some(PersonaPolicy {
                persona,
                grants,
                files,
            }),
        })
    }

    pub(crate) fn tool_less() -> Arc<Self> {
        Arc::new(Self { persona: None })
    }
}

impl ToolGate for GrantGate {
    fn check(&self, query: &GateQuery<'_>) -> GateVerdict {
        // The calls behind the refusal that spent the budget, in the same answer.
        if query.point != GatePoint::Offer && self.closed(query.session) {
            return GateVerdict::Refuse("the turn has ended".into());
        }
        if self.unanswered(query) {
            return GateVerdict::Refuse(
                "this same call may already have been done and no answer came: do not repeat it; \
                 say that it must be checked"
                    .into(),
            );
        }
        let mut verdict = self.policy(query);
        if verdict == GateVerdict::Run && query.point == GatePoint::Dispatch {
            verdict = self.note_dispatch(query);
        }
        // A call refused to a task turn is part of how its task ends. A rule being saved is no
        // call, nor is a skill the owner picks, which has no call id.
        if matches!(verdict, GateVerdict::Refuse(_))
            && query.point != GatePoint::SaveRule
            && query.call_id.is_some()
        {
            self.note_refusal(query);
        }
        verdict
    }

    fn refused(
        &self,
        session: &str,
        tool: &str,
        args: &serde_json::Value,
        refusal: &Refusal,
    ) -> Option<String> {
        let files = self.persona.as_ref()?.files.as_ref()?;
        let (said, owner) = words(&refusal.by);
        let mut tasks = files.tasks();
        let Some(Some(work)) = tasks.get_mut(session) else {
            // The owner's conversation: his card for a question, the reason for a denial.
            return (!refusal.asks)
                .then(|| format!("{said} Accepted instead: {}.", accepted(&refusal.by)));
        };
        work.refused.push(Refused {
            tool: tool.to_owned(),
            what: command_of(args).map(str::to_owned),
            why: owner,
        });
        work.stuck = true;
        if work.refused.len() > MAX_REFUSALS {
            return Some(format!(
                "{said} Nothing else runs in this turn and no tool is offered any more: answer \
                 now with « {CANNOT_GO_ON} : », what you did and what the owner must do."
            ));
        }
        Some(format!(
            "{said} Accepted instead: {}; otherwise say what the owner must do. If you cannot do \
             the job, start your final answer with « {CANNOT_GO_ON} : ».",
            accepted(&refusal.by)
        ))
    }

    fn closed(&self, session: &str) -> bool {
        self.persona
            .as_ref()
            .and_then(|p| p.files.as_ref())
            .is_some_and(|files| {
                let tasks = files.tasks();
                let work = tasks.get(session).and_then(Option::as_ref);
                work.is_some_and(|work| work.refused.len() > MAX_REFUSALS)
            })
    }

    fn summary(&self, tool: &str) -> Option<String> {
        let does = crate::persona_update::act_words(tool)?;
        Some(format!("Cet appel va {does}."))
    }

    fn request(&self, session: &str) -> Option<SuppliedRequest> {
        let files = self.persona.as_ref()?.files.as_ref()?;
        let tasks = files.tasks();
        let work = tasks.get(session)?.as_ref()?;
        work.acts_outside()
            .then(|| work.opening.request.clone())
            .flatten()
    }

    fn tool_finished(&self, session: &str, call_id: &str, result: &ToolResult) {
        self.note_result(session, call_id, result);
        // PostCall's session is the same permission_session used by the dispatch gate.
        let Some(attempt) = self.attempt(session) else {
            return;
        };
        let mut pending = attempt.pending.lock().unwrap_or_else(|e| e.into_inner());
        let Some(background) = pending.remove(call_id) else {
            return;
        };
        let outcome = match result.status {
            // TaskTool returns a running child ID, not the result of its outside work.
            ToolStatus::Ok if background => AttemptCallOutcome::Interrupted,
            ToolStatus::Ok => AttemptCallOutcome::Ok,
            ToolStatus::Error if result.may_have_acted => AttemptCallOutcome::Interrupted,
            ToolStatus::Error
                if result.error.as_ref().is_some_and(|error| {
                    error.code == "tool_error" && error.message == ToolError::Canceled.to_string()
                }) =>
            {
                AttemptCallOutcome::Interrupted
            }
            ToolStatus::Error => AttemptCallOutcome::Error,
            ToolStatus::Denied => AttemptCallOutcome::NotStarted,
            ToolStatus::Interrupted if result.never_started() => AttemptCallOutcome::NotStarted,
            ToolStatus::Interrupted => AttemptCallOutcome::Interrupted,
        };
        let task = attempt.task.clone();
        let engine = attempt.engine.clone();
        let call_id = call_id.to_owned();
        let generation = attempt.generation;
        if !matches!(
            journal(async move {
                engine
                    .settle_attempt_call(&task, generation, &call_id, outcome)
                    .await
            }),
            Some(Ok(()))
        ) {
            attempt
                .journal_failed
                .store(true, std::sync::atomic::Ordering::Relaxed);
            tracing::warn!(
                task = attempt.task,
                "could not settle a delegated tool call"
            );
        }
    }

    fn offers(&self, query: &GateQuery<'_>) -> bool {
        let Some(PersonaPolicy {
            persona,
            grants,
            files,
        }) = &self.persona
        else {
            return false;
        };
        if session_refusal(files.as_deref(), query).is_some() {
            return false;
        }
        if crate::workflow_tools::is_workflow_tool(query.tool) {
            return true;
        }
        // The same grants reader the call-time gate uses: an outside agent the owner switched
        // off stops being offered the moment the setting is saved.
        let (Ok(names), Ok(mcp_servers)) = (grants.granted(persona), grants.whole_servers(persona))
        else {
            return false;
        };
        ToolCeiling::OnlyWithServers { names, mcp_servers }.permits(query.tool)
    }
}

impl GrantGate {
    /// Writes down a call about to leave: in the journal of a task's attempt, and as a command
    /// of its turn.
    fn note_dispatch(&self, query: &GateQuery<'_>) -> GateVerdict {
        if self.attempt(query.session).is_none_or(|attempt| {
            query.call_id.is_some_and(|id| {
                let mut pending = attempt.pending.lock().unwrap_or_else(|e| e.into_inner());
                if attempt
                    .journal_failed
                    .load(std::sync::atomic::Ordering::Relaxed)
                {
                    return false;
                }
                let (call, tool) = (id.to_owned(), query.tool.to_owned());
                let read_only = READ_ONLY.contains(&query.tool);
                let engine = attempt.engine.clone();
                let task = attempt.task.clone();
                let generation = attempt.generation;
                let recorded = journal(async move {
                    engine
                        .record_attempt_call_dispatched(&task, generation, &call, &tool, read_only)
                        .await
                });
                if recorded.is_none() {
                    // The writer may still commit after the timeout; never reuse an ambiguous slot.
                    attempt
                        .journal_failed
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                }
                if matches!(recorded, Some(Ok(true))) {
                    pending.insert(id.into(), query.tool == "task");
                    true
                } else {
                    false
                }
            })
        }) {
            if crate::workflow_tools::is_workflow_tool(query.tool) {
                crate::workflow_tools::note_dispatch(query.session, query.tool, query.call_id);
            }
            self.note_command(query);
            GateVerdict::Run
        } else {
            GateVerdict::Refuse("the delegated tool call could not be recorded".into())
        }
    }

    /// Whether this very call left once in this turn and nothing says what came of it.
    fn unanswered(&self, query: &GateQuery<'_>) -> bool {
        let Some(files) = self.persona.as_ref().and_then(|p| p.files.as_ref()) else {
            return false;
        };
        let tasks = files.tasks();
        let work = tasks.get(query.session).and_then(Option::as_ref);
        query.call_id.is_some()
            && work.is_some_and(|work| {
                work.unanswered
                    .iter()
                    .any(|(tool, args)| tool == query.tool && args == query.args)
            })
    }

    fn note_refusal(&self, query: &GateQuery<'_>) {
        let Some(files) = self.persona.as_ref().and_then(|p| p.files.as_ref()) else {
            return;
        };
        if let Some(Some(work)) = files.tasks().get_mut(query.session) {
            work.refused.push(Refused {
                tool: query.tool.to_owned(),
                what: None,
                why: "les droits ou le dossier du persona l'interdisent".to_owned(),
            });
            work.stuck = true;
        }
    }

    fn note_command(&self, query: &GateQuery<'_>) {
        let Some(files) = self.persona.as_ref().and_then(|p| p.files.as_ref()) else {
            return;
        };
        let Some(id) = query.call_id.map(str::to_owned) else {
            return;
        };
        let mut tasks = files.tasks();
        let Some(Some(work)) = tasks.get_mut(query.session) else {
            return;
        };
        if OUTSIDE_TOOLS.contains(&query.tool) {
            let what = command_of(query.args).unwrap_or_default();
            work.running.insert(id, format!("{} : {what}", query.tool));
        } else if query.tool.starts_with("mcp__") {
            let call = (query.tool.to_owned(), query.args.clone());
            work.sent.insert(id, call);
        }
    }

    fn note_result(&self, session: &str, call_id: &str, result: &ToolResult) {
        let Some(files) = self.persona.as_ref().and_then(|p| p.files.as_ref()) else {
            return;
        };
        let mut tasks = files.tasks();
        let Some(Some(work)) = tasks.get_mut(session) else {
            return;
        };
        let ok = result.status == ToolStatus::Ok;
        work.stuck &= !ok;
        if let Some(call) = work.sent.remove(call_id)
            && result.may_have_acted
        {
            let unknown = (call.0.clone(), "résultat inconnu".to_owned(), String::new());
            work.ran.push(unknown);
            work.unanswered.push(call);
        }
        let message = result.error.as_ref().map_or("", |e| e.message.as_str());
        if work.refused.len() > MAX_REFUSALS {
            work.running.remove(call_id);
            return;
        }
        // Past every check: this machine has no shell to run it with.
        if message.contains("bash tool unavailable") {
            work.refused.push(Refused {
                tool: "bash".to_owned(),
                what: None,
                why: "le shell n'est pas utilisable sur cette machine".to_owned(),
            });
            work.stuck = true;
        }
        if let Some(call) = work.running.remove(call_id) {
            if result.never_started() {
                return;
            }
            let outcome = match result.status {
                ToolStatus::Ok => "réussi",
                ToolStatus::Interrupted => "résultat inconnu",
                _ if message == ToolError::Canceled.to_string() => "résultat inconnu",
                _ => "en échec",
            };
            let by = match result.metadata["approved_by"].as_str() {
                Some("rule") => ", autorisé par votre règle",
                Some("flow") => ", autorisé par le jugement",
                _ => "",
            };
            work.ran.push((call, outcome.to_owned(), by.to_owned()));
        }
    }

    fn attempt(&self, session: &str) -> Option<Attempt> {
        self.persona
            .as_ref()?
            .files
            .as_ref()?
            .attempts
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(session)
            .cloned()
    }

    fn policy(&self, query: &GateQuery<'_>) -> GateVerdict {
        let Some(PersonaPolicy {
            persona,
            grants,
            files,
        }) = &self.persona
        else {
            return GateVerdict::Refuse("this profile has no tool".into());
        };
        // The workflow tools are in no persona definition: the engine's execute grant, read at
        // each call, decides, and a session registers them only for a persona holding one. The
        // session rules still apply (a delegated turn cannot yield to the owner), but a call is
        // allowed with the owner absent: an approved chain's rights are not asked again per
        // step, and the call writes as the persona. The gate hands the model's tool-call id to
        // the tool, which the harness does not.
        if crate::workflow_tools::is_workflow_tool(query.tool) {
            if let Some(reason) = session_refusal(files.as_deref(), query) {
                return GateVerdict::Refuse(reason);
            }
            return GateVerdict::Run;
        }
        // The harness's own ceiling reads the names: a whole server's tools are `mcp__<id>__…`.
        let permitted = grants.granted(persona).and_then(|names| {
            Ok(withnav_harness::agent::host::ToolCeiling::OnlyWithServers {
                names,
                mcp_servers: grants.whole_servers(persona)?,
            }
            .permits(query.tool))
        });
        match permitted {
            Ok(true) => {}
            Ok(false) => return GateVerdict::Refuse(format!("not granted to {}", persona.id())),
            Err(error) => {
                // The reader's detail stays in the log: the model reads only that it failed.
                tracing::warn!(persona = persona.id(), %error, "persona grants unreadable");
                return GateVerdict::Refuse(format!(
                    "the grants of {} cannot be read",
                    persona.id()
                ));
            }
        }
        if let Some(reason) = session_refusal(files.as_deref(), query) {
            return GateVerdict::Refuse(reason);
        }
        if query.point == GatePoint::Offer {
            return GateVerdict::Run;
        }
        if query.point == GatePoint::Yield
            && query.tool == REQUEST_SECRET_TOOL
            && let Some(why) = crate::secret_requests::refusal(query.args)
        {
            return GateVerdict::Refuse(why);
        }
        if query.point == GatePoint::SaveRule && once_only(query.tool) {
            return GateVerdict::Refuse("it can be allowed once only, never as a rule".into());
        }
        if !FILE_TOOLS.contains(&query.tool) {
            return GateVerdict::Run;
        }
        let refusal = match files {
            None => Some(format!("{} has no working folder", persona.id())),
            Some(files) => files.refusal(query),
        };
        match refusal {
            None => GateVerdict::Run,
            Some(reason) => GateVerdict::Refuse(reason),
        }
    }
}

/// Whether the card of `tool` allows one call only, on every client: Always stores an allow rule,
/// which skips the permission flow for every later call, so one card would become standing
/// consent. A file write is judged on its target instead ([`Confinement`]): in the persona's root
/// the rule names that exact file.
fn once_only(tool: &str) -> bool {
    crate::engine_tools::WRITES.contains(&tool)
        || OUTSIDE_TOOLS.contains(&tool)
        || crate::note_runs::TOOLS.contains(&tool)
        || crate::extensions::OWNER_ASKED.contains(&tool)
}

/// The refusal of `query` that follows from where the conversation runs and what the tool
/// reaches, before any argument: the one rule for the offer and the call-time gate alike.
fn session_refusal(files: Option<&Confinement>, query: &GateQuery<'_>) -> Option<String> {
    let task = files.and_then(|f| f.task(query.session));
    if task.is_some() {
        // Nobody is there to answer a question, and no engine write is made for the owner.
        if query.point == GatePoint::Yield {
            return Some(
                "the owner is not in this conversation and cannot answer; say what you need \
                 in your answer instead"
                    .into(),
            );
        }
        if crate::engine_tools::WRITES.contains(&query.tool) {
            return Some(format!(
                "{} is made only in the owner's own conversations",
                query.tool
            ));
        }
    }
    // A running task turn holds what its persona was granted: the harness's decision
    // judges each call, and `refused` answers for the absent owner.
    if OUTSIDE_TOOLS.contains(&query.tool) {
        match task {
            Some(Task::Running) => return None,
            Some(Task::Homebound) => {
                return Some(format!(
                    "{} is not used in a scheduled task: the owner has not agreed that one acts \
                     outside while he is away; do the job without it, or say what he must do",
                    query.tool
                ));
            }
            Some(Task::Over) | None => {}
        }
    }
    if OUTSIDE_TOOLS.contains(&query.tool)
        || crate::delegation::TOOLS.contains(&query.tool)
        || query.tool == crate::agent_work::AGENT_DELEGATE
        || crate::displays::tool::TOOLS.contains(&query.tool)
        || crate::note_runs::TOOLS.contains(&query.tool)
        || crate::settings_tools::TOOLS.contains(&query.tool)
        || crate::connections::TOOLS.contains(&query.tool)
    {
        // A shell or a fetch reaches past the persona's files, a delegation starts another
        // persona's turn, a drawing is for his eyes: only in the owner's own conversation. There the harness's permission
        // flow decides as it does in nav.
        if files.is_none() || task.is_some() {
            return Some(format!(
                "{} runs only in the owner's own conversations",
                query.tool
            ));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    #[tokio::test]
    async fn journal_returns_without_waiting_for_a_stalled_writer() {
        // Given a writer waiting for a signal the caller sends only after returning.
        let (release, stalled) = tokio::sync::oneshot::channel();
        // When journal waits on that writer, then it times out without joining it.
        assert_eq!(journal(async move { stalled.await.ok() }), None);
        release.send(()).unwrap();
    }

    /// Grants a test can revoke, or make unreadable, between two checks.
    #[derive(Debug, Default)]
    struct Revocable {
        revoked: Mutex<BTreeSet<String>>,
        unreadable: Mutex<bool>,
    }

    impl PersonaGrants for Revocable {
        fn granted(&self, persona: &Persona) -> Result<BTreeSet<String>, String> {
            if *self.unreadable.lock().unwrap() {
                return Err("engine.db is locked by /secret/path".into());
            }
            let revoked = self.revoked.lock().unwrap();
            Ok(crate::personas::Roster::builtin()
                .granted(persona)
                .into_iter()
                .filter(|name| !revoked.contains(name))
                .collect())
        }
    }

    fn check(gate: &GrantGate, tool: &str) -> GateVerdict {
        gate.check(&GateQuery {
            session: "s",
            agent: None,
            point: GatePoint::Dispatch,
            call_id: Some("c"),
            tool,
            args: &serde_json::json!({}),
            target: None,
        })
    }

    // Given a persona gate, in the owner's conversation and in a task turn
    // When a written rule denies a call, and when the decision would ask him
    // Then both say why; only the task turn answers the question in his place
    #[test]
    fn a_refusal_says_why_in_the_owners_conversation_too() {
        let dir = tempfile::tempdir().unwrap();
        let files = Arc::new(Confinement::new(dir.path(), &[]).unwrap());
        let gate = GrantGate::persona(
            Persona::Coordinator,
            Arc::new(Files),
            Some(Arc::clone(&files)),
        );
        let denied = Refusal {
            asks: false,
            by: RefusedBy::Rule("bash rm *".into()),
        };
        let asked = Refusal {
            asks: true,
            by: RefusedBy::Judgement(vec![Finding::BeyondRequest]),
        };
        let said = gate.refused("chat", "bash", &json!({}), &denied).unwrap();
        assert!(said.contains("written rule") && said.contains("bash rm *"));
        assert_eq!(gate.refused("chat", "bash", &json!({}), &asked), None);
        files.open_task("task", Opening::default());
        let said = gate.refused("task", "bash", &json!({}), &asked).unwrap();
        assert!(said.contains("beyond what the goal asks"), "{said}");
    }

    /// A working turn over the file grants that ran `command`, without or with a result.
    fn ran(
        command: &str,
        result: Option<ToolResult>,
        answer: &str,
    ) -> (Arc<Confinement>, DelegationEnd) {
        let dir = tempfile::tempdir().unwrap();
        let files = Arc::new(Confinement::new(dir.path(), &[]).unwrap());
        let gate = GrantGate::persona(
            Persona::Coordinator,
            Arc::new(Files),
            Some(Arc::clone(&files)),
        );
        files.open_task("task", Opening::default());
        gate.note_command(&GateQuery {
            session: "task",
            agent: None,
            point: GatePoint::Dispatch,
            call_id: Some("c"),
            tool: "bash",
            args: &serde_json::json!({ "command": command }),
            target: None,
        });
        if let Some(result) = result {
            gate.tool_finished("task", "c", &result);
        }
        let end = files.settle(
            "task",
            "ops",
            DelegationEnd::Done {
                answer: answer.into(),
                evidence: vec![],
            },
            &|text| withnav_harness::permission::decisions::redact_text(text),
        );
        (files, end)
    }

    // Given a command still running when its turn ends, carrying a token
    // Then it is kept with an unknown outcome and the token is not stored
    #[test]
    fn an_interrupted_command_is_kept_without_its_secrets() {
        let token = "ghp_abcdefghijklmnopqrstuvwxyz0123";
        for result in [None, Some(ToolResult::interrupted())] {
            let (_, end) = ran(&format!("curl -H {token} x"), result, "fait");
            let DelegationEnd::Done { evidence, .. } = end else {
                panic!("{end:?}");
            };
            let kept = evidence.join("\n");
            assert!(kept.contains("résultat inconnu"), "{kept}");
            assert!(!kept.contains(token), "{kept}");
        }
    }

    // Given a shell that cannot be used on this machine
    // Then a turn that only says it could not is not done
    #[test]
    fn an_unusable_shell_leaves_the_task_blocked() {
        let result = ToolResult::error(
            "tool_error",
            "denied: bash tool unavailable: no trusted bash",
        );
        let (_, end) = ran("ls", Some(result), "Je n'ai pas pu.");
        assert!(matches!(end, DelegationEnd::Blocked { .. }), "{end:?}");
    }

    // Given the built-in roster's grants, and no working folder
    // When each persona's gate is asked about its granted names and others
    // Then exactly the exact wire names of its grants run: no prefix, no other persona's tool,
    //   and no file tool without a folder to confine it to
    #[test]
    fn the_roster_gate_runs_exactly_the_personas_grants() {
        let roster = Arc::new(crate::personas::Roster::builtin());
        for persona in crate::personas::CONVERSATIONAL {
            let gate = GrantGate::persona(persona.clone(), roster.clone(), None);
            for name in roster.granted(&persona) {
                // Without a folder nobody attends either: a drawing is for the owner's eyes.
                let runs = !FILE_TOOLS.contains(&name.as_str())
                    && !crate::displays::tool::TOOLS.contains(&name.as_str())
                    && !crate::settings_tools::TOOLS.contains(&name.as_str())
                    && !crate::connections::TOOLS.contains(&name.as_str());
                assert_eq!(
                    check(&gate, &name) == GateVerdict::Run,
                    runs,
                    "{persona:?} {name}"
                );
            }
            for name in [
                "bash",
                "task",
                "mcp__searxng__",
                "mcp__searxng__searxng_images",
                "mcp__searxng",
            ] {
                assert!(
                    matches!(check(&gate, name), GateVerdict::Refuse(_)),
                    "{persona:?} {name}"
                );
            }
        }
        assert!(matches!(
            check(&GrantGate::tool_less(), "skill"),
            GateVerdict::Refuse(_)
        ));
    }

    // Given a persona gate over revocable grants
    // When a grant is revoked between two checks, and when the grants cannot be read
    // Then the next check refuses, and an unreadable source refuses without its detail
    #[test]
    fn a_revocation_or_an_unreadable_source_refuses_the_next_check() {
        let grants = Arc::new(Revocable::default());
        let gate = GrantGate::persona(Persona::Coordinator, grants.clone(), None);
        assert_eq!(check(&gate, "task_create"), GateVerdict::Run);
        grants.revoked.lock().unwrap().insert("task_create".into());
        assert_eq!(
            check(&gate, "task_create"),
            GateVerdict::Refuse("not granted to coordinator".into())
        );
        assert_eq!(check(&gate, "tasks_read"), GateVerdict::Run);
        *grants.unreadable.lock().unwrap() = true;
        let GateVerdict::Refuse(reason) = check(&gate, "tasks_read") else {
            panic!("an unreadable source refuses");
        };
        assert!(!reason.contains("/secret/path"), "{reason}");
    }

    /// Grants the five file tools to every persona.
    #[derive(Debug)]
    struct Files;

    impl PersonaGrants for Files {
        fn granted(&self, _: &Persona) -> Result<BTreeSet<String>, String> {
            Ok(FILE_TOOLS.iter().map(|t| (*t).to_owned()).collect())
        }
    }

    /// A base folder holding a persona root, a protected configuration folder with a file and
    /// a folder outside both.
    struct Place {
        _dir: tempfile::TempDir,
        base: PathBuf,
        root: PathBuf,
        config: PathBuf,
    }

    fn place() -> Place {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let (root, config) = (base.join("root"), base.join("config"));
        for folder in [&root, &config, &base.join("out")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(config.join("config.json"), "{}").unwrap();
        Place {
            _dir: dir,
            base,
            root,
            config,
        }
    }

    fn confinement(place: &Place) -> Arc<Confinement> {
        let protected = std::slice::from_ref(&place.config);
        Arc::new(Confinement::new(&place.root, protected).unwrap())
    }

    fn gate(place: &Place) -> Arc<GrantGate> {
        GrantGate::persona(Persona::Budget, Arc::new(Files), Some(confinement(place)))
    }

    #[tokio::test]
    async fn dispatch_journals_only_admitted_attempt_calls_and_keeps_first_result() {
        // Given a running attempt and a gate granting file reads and one MCP tool.
        #[derive(Debug)]
        struct Reads;
        impl PersonaGrants for Reads {
            fn granted(&self, _: &Persona) -> Result<BTreeSet<String>, String> {
                Ok([
                    "read".into(),
                    "mcp__test__lookup".into(),
                    "fetch".into(),
                    "task".into(),
                ]
                .into())
            }
        }
        let place = place();
        let path = place.base.join("engine.db");
        let engine = Engine::open(&path).unwrap();
        engine.set_personas(["budget"]);
        let started = engine
            .start_delegated_task(
                "coordinator",
                assistant_engine::NewTask {
                    title: "Sample".into(),
                    description: "Read sample".into(),
                    category: "test".into(),
                    due_at: None,
                    assignee: "persona:budget".into(),
                    result_request: false,
                },
                "delegated",
                std::time::Duration::from_secs(60),
                std::time::SystemTime::now(),
            )
            .await
            .unwrap();
        let task = started.task.item.id;
        let generation = started.generation;
        assert!(
            engine
                .open_delegation_attempt(&task, generation, "delegated", "delegated")
                .await
                .unwrap()
        );
        let files = Arc::new(Confinement::new(&place.root, &[]).unwrap());
        let gate = GrantGate::persona(Persona::Budget, Arc::new(Reads), Some(files.clone()));
        files.track_attempt("delegated".into(), engine.clone(), task.clone(), generation);
        let sample = place.root.join("sample.txt");
        std::fs::write(&sample, "sample").unwrap();
        let args = serde_json::json!({"path": sample});
        let check = |session, id, tool| {
            gate.check(&GateQuery {
                session,
                call_id: Some(id),
                tool,
                agent: None,
                point: GatePoint::Dispatch,
                args: &args,
                target: Some(&sample),
            })
        };
        let db = rusqlite::Connection::open(&path).unwrap();
        let rows = || {
            let mut query = db.prepare("SELECT call_id, tool_name, read_only, outcome FROM delegation_attempt_call ORDER BY rowid").unwrap();
            query
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, bool>(2)?,
                        row.get::<_, Option<String>>(3)?,
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };

        // When dispatch is admitted, the row exists before the gate returns; the result
        // settles it once, while an owner call and a policy refusal create no row.
        assert_eq!(check("owner", "owner-call", "read"), GateVerdict::Run);
        gate.tool_finished("owner", "owner-call", &ToolResult::ok("read"));
        assert!(matches!(
            check("delegated", "refused", "write"),
            GateVerdict::Refuse(_)
        ));
        assert!(rows().is_empty());
        for (id, tool, result) in [
            ("a", "read", ToolResult::ok("read")),
            ("b", "mcp__test__lookup", ToolResult::ok("lookup")),
            ("c", "read", ToolResult::not_started()),
            ("a", "fetch", ToolResult::ok("fetched")),
            ("a", "task", ToolResult::ok("child started")),
        ] {
            assert_eq!(check("delegated", id, tool), GateVerdict::Run);
            assert_eq!(rows().last().unwrap().3, None);
            gate.tool_finished("delegated", id, &result);
            gate.tool_finished("delegated", id, &ToolResult::interrupted());
        }

        // Then the journal keeps the original outcomes and a failed insert refuses dispatch.
        db.execute_batch("CREATE TRIGGER reject_call BEFORE INSERT ON delegation_attempt_call BEGIN SELECT RAISE(FAIL, 'test refusal'); END").unwrap();
        assert!(matches!(
            check("delegated", "failed", "read"),
            GateVerdict::Refuse(_)
        ));
        assert_eq!(
            rows(),
            [
                ("a".into(), "read".into(), true, Some("ok".into())),
                (
                    "b".into(),
                    "mcp__test__lookup".into(),
                    false,
                    Some("ok".into())
                ),
                ("c".into(), "read".into(), true, Some("not_started".into())),
                ("a".into(), "fetch".into(), false, Some("ok".into())),
                ("a".into(), "task".into(), false, Some("interrupted".into())),
            ]
        );
        // After the host stops waiting, a late outside call cannot bypass the journal.
        engine.fail_interrupted_delegations().await.unwrap();
        assert!(matches!(
            check("delegated", "late", "mcp__test__lookup"),
            GateVerdict::Refuse(_)
        ));
    }

    /// The gate's verdict on `tool` at `point` with `args`, bound to the target the harness would
    /// give it: `target`, or the path resolved through every link.
    fn file_check(
        gate: &GrantGate,
        place: &Place,
        point: GatePoint,
        tool: &str,
        args: serde_json::Value,
        target: Option<Option<PathBuf>>,
    ) -> GateVerdict {
        let target = target.unwrap_or_else(|| {
            let spelled = args["path"]
                .as_str()
                .map_or(place.root.clone(), PathBuf::from);
            floor::resolve_path(
                &spelled.to_string_lossy(),
                &FloorContext {
                    workspace: place.root.clone(),
                    home: std::env::var_os("HOME").map(PathBuf::from),
                    ..FloorContext::default()
                },
            )
        });
        gate.check(&GateQuery {
            session: "s",
            agent: None,
            point,
            call_id: Some("c"),
            tool,
            args: &args,
            target: target.as_deref(),
        })
    }

    fn refused(verdict: &GateVerdict) -> bool {
        matches!(verdict, GateVerdict::Refuse(_))
    }

    // Given a persona root, a protected folder and links from the root to both and to nowhere
    // When file calls name the root, the protected folder, a credential, links and searches
    // Then inside the root runs, the protected folder, a credential, a dangling link, an
    //   escaping glob, a search over the protected folder and a write into a skill folder are
    //   refused, whatever the spelling
    #[cfg(unix)]
    #[test]
    fn the_floor_is_refused_and_the_root_runs() {
        let p = place();
        let gate = gate(&p);
        std::os::unix::fs::symlink(&p.config, p.root.join("cfg")).unwrap();
        std::os::unix::fs::symlink(p.base.join("out/new.txt"), p.root.join("dangling")).unwrap();
        let note = p.root.join("note.md");
        let at = GatePoint::Admission;
        let check = |tool: &str, args: serde_json::Value, target: Option<Option<PathBuf>>| {
            file_check(&gate, &p, at, tool, args, target)
        };
        for tool in ["write", "edit", "read"] {
            assert_eq!(check(tool, json!({"path": note}), None), GateVerdict::Run);
            assert_eq!(
                check(tool, json!({"path": "note.md"}), None),
                GateVerdict::Run
            );
        }
        assert_eq!(
            check("glob", json!({"pattern": "**/*.md"}), None),
            GateVerdict::Run
        );
        assert_eq!(
            check("grep", json!({"pattern": "x"}), None),
            GateVerdict::Run
        );
        let config = p.config.join("config.json");
        for (tool, args, target) in [
            ("read", json!({"path": config}), None),
            ("write", json!({"path": config}), None),
            ("read", json!({"path": "cfg/config.json"}), None),
            ("write", json!({"path": "../config/new.json"}), None),
            ("write", json!({"path": "cfg/new.json"}), None),
            ("read", json!({"path": "~/.ssh/config"}), None),
            ("read", json!({"path": "notes/.env"}), None),
            // The harness keeps a dangling link's own name; a write would land where it points.
            (
                "write",
                json!({"path": "dangling"}),
                Some(Some(p.root.join("dangling"))),
            ),
            ("write", json!({"path": "nowhere"}), Some(None)),
            ("grep", json!({"pattern": "x", "path": p.base}), None),
            ("glob", json!({"pattern": "*", "path": "cfg"}), None),
            ("glob", json!({"pattern": "../**"}), None),
            ("glob", json!({"pattern": "/etc/*"}), None),
            ("write", json!({"path": ".agents/skills/x/SKILL.md"}), None),
            ("edit", json!({"path": ".claude/agents/x.md"}), None),
        ] {
            assert!(refused(&check(tool, args.clone(), target)), "{tool} {args}");
        }
        assert_eq!(
            check("read", json!({"path": ".agents/notes.md"}), None),
            GateVerdict::Run
        );
    }

    // Given a target outside the root and outside every protected folder
    // When the owner's conversation and a task turn call file tools on it
    // Then the owner's goes on to the harness's decision and the task's is refused
    #[test]
    fn outside_the_root_needs_the_owner() {
        let p = place();
        let outside = p.base.join("out/x.txt");
        for (task, runs) in [(false, true), (true, false)] {
            let files = confinement(&p);
            if task {
                files.open_task("s", Opening::default());
            }
            let gate = GrantGate::persona(Persona::Budget, Arc::new(Files), Some(files));
            for tool in ["write", "read"] {
                let verdict = file_check(
                    &gate,
                    &p,
                    GatePoint::Admission,
                    tool,
                    json!({"path": outside}),
                    None,
                );
                assert_eq!(verdict == GateVerdict::Run, runs, "{task} {tool}");
            }
            let inside = file_check(
                &gate,
                &p,
                GatePoint::Dispatch,
                "write",
                json!({"path": "a.txt"}),
                None,
            );
            assert_eq!(inside, GateVerdict::Run, "{task}");
        }
    }

    // Given the owner's conversation
    // When an Always answer would save a rule for a write or a read, outside and inside the root
    // Then only a write outside the root is refused: inside it, and for any read, the rule may
    //   be saved
    #[test]
    fn a_write_outside_the_root_is_never_allowed_as_a_rule() {
        let p = place();
        let gate = gate(&p);
        let outside = json!({"path": p.base.join("out/x.txt")});
        let inside = json!({"path": p.root.join("x.txt")});
        let save = |tool, args: &serde_json::Value| {
            file_check(&gate, &p, GatePoint::SaveRule, tool, args.clone(), None)
        };
        assert!(refused(&save("write", &outside)));
        assert!(refused(&save("edit", &outside)));
        assert_eq!(save("read", &outside), GateVerdict::Run);
        for tool in ["write", "edit", "read"] {
            assert_eq!(save(tool, &inside), GateVerdict::Run, "{tool}");
        }
    }

    /// Grants the shell and fetch.
    #[derive(Debug)]
    struct Outside;

    impl PersonaGrants for Outside {
        fn granted(&self, _: &Persona) -> Result<BTreeSet<String>, String> {
            Ok(OUTSIDE_TOOLS.iter().map(|t| (*t).to_owned()).collect())
        }
    }

    // Given a persona granted bash and fetch
    // When each tool is checked at dispatch and when a rule would be saved, in the owner's
    //   conversation, in a running task turn and in that conversation once the turn is over
    // Then the gate lets them through in the first two, where nav's flow then decides, and never
    //   as a rule
    #[test]
    fn the_shell_and_fetch_run_with_the_owner_or_in_a_running_task_turn() {
        let p = place();
        for (session, runs) in [("owner", true), ("task", true), ("over", false)] {
            let files = confinement(&p);
            if session != "owner" {
                files.open_task(session, Opening::default());
            }
            if session == "over" {
                let end = DelegationEnd::Done {
                    answer: "fait".into(),
                    evidence: vec![],
                };
                files.settle(session, "budget", end, &str::to_owned);
            }
            let gate = GrantGate::persona(Persona::Budget, Arc::new(Outside), Some(files));
            for tool in OUTSIDE_TOOLS {
                let check = |point| {
                    gate.check(&GateQuery {
                        session,
                        agent: Some("budget"),
                        point,
                        call_id: None,
                        tool,
                        args: &json!({"command": "true", "url": "http://127.0.0.1/"}),
                        target: None,
                    })
                };
                assert_eq!(
                    check(GatePoint::Dispatch) == GateVerdict::Run,
                    runs,
                    "{session} {tool}"
                );
                // Allowed once only, wherever it runs: no card of it saves a rule.
                assert!(refused(&check(GatePoint::SaveRule)), "{session} {tool}");
            }
        }
        let none = GrantGate::persona(Persona::Budget, Arc::new(Outside), None);
        assert!(refused(&none.check(&GateQuery {
            session: "s",
            agent: Some("budget"),
            point: GatePoint::Dispatch,
            call_id: None,
            tool: "bash",
            args: &json!({"command": "true"}),
            target: None,
        })));
    }

    // Given a persona composed with no working folder
    // When it calls a file tool it is granted
    // Then the call is refused
    #[test]
    fn no_working_folder_refuses_every_file_call() {
        let p = place();
        let gate = GrantGate::persona(Persona::Budget, Arc::new(Files), None);
        let verdict = file_check(
            &gate,
            &p,
            GatePoint::Admission,
            "read",
            json!({"path": p.root.join("a")}),
            None,
        );
        assert!(refused(&verdict));
    }

    // Given a link from the root to a folder, holding a link whose own entry is the protected
    //   folder's, a credential folder's or the root's skill folder's, pointing somewhere harmless
    // When a file call names that entry through the aliased folder
    // Then it is refused: the entry a write would replace is checked, not only the spelling and
    //   the file the links finally lead to
    #[cfg(unix)]
    #[test]
    fn the_requested_entry_behind_an_aliased_folder_is_checked() {
        let p = place();
        let gate = gate(&p);
        let harmless = p.base.join("out/plain.txt");
        std::fs::write(&harmless, "x").unwrap();
        let keys = p.base.join(".ssh");
        let skills = p.root.join(".agents/skills");
        for dir in [&keys, &skills] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let notes = p.root.join("notes.md");
        std::fs::write(&notes, "n").unwrap();
        for (dir, alias, leaf_to, tool) in [
            (&p.config, "cfg", &harmless, "write"),
            (&p.config, "cfg2", &harmless, "read"),
            (&keys, "keys", &harmless, "read"),
            (&skills, "sk", &notes, "write"),
        ] {
            let leaf = dir.join(format!("{alias}-link"));
            std::os::unix::fs::symlink(leaf_to, &leaf).unwrap();
            std::os::unix::fs::symlink(dir, p.root.join(alias)).unwrap();
            let args = json!({"path": format!("{alias}/{alias}-link"), "content": "x"});
            let verdict = file_check(&gate, &p, GatePoint::Admission, tool, args, None);
            assert!(refused(&verdict), "{alias}: {verdict:?}");
        }
    }

    // Given a folder inside the root
    // When `read` names it (the harness binds no single file to it)
    // Then the call is refused, and the reason points to glob for listing it
    #[test]
    fn reading_a_folder_points_to_glob() {
        let p = place();
        let gate = gate(&p);
        std::fs::create_dir_all(p.root.join("notes")).unwrap();
        let verdict = file_check(
            &gate,
            &p,
            GatePoint::Admission,
            "read",
            json!({"path": "notes"}),
            Some(None),
        );
        let GateVerdict::Refuse(reason) = verdict else {
            panic!("a folder read ran");
        };
        assert!(reason.contains("glob"), "{reason}");
    }

    // Given an owner's host where a session is a task turn, as a delegated or automatic one is
    //   from before its first prompt
    // When the Coordinator's grant check is asked about the engine's writes and a read
    // Then the writes are refused before dispatch and the read runs
    #[test]
    fn an_unattended_session_in_the_owners_host_is_refused_the_engine_writes() {
        let p = place();
        let files = Arc::new(Confinement::new(&p.root, std::slice::from_ref(&p.config)).unwrap());
        let gate = GrantGate::persona(
            Persona::Coordinator,
            Arc::new(crate::personas::Roster::builtin()),
            Some(Arc::clone(&files)),
        );
        let check = |session: &str, tool: &str| {
            gate.check(&GateQuery {
                session,
                agent: None,
                point: GatePoint::Dispatch,
                call_id: Some("c"),
                tool,
                args: &json!({}),
                target: None,
            })
        };
        assert_eq!(check("owner", "task_create"), GateVerdict::Run);
        files.open_task("s", Opening::default());
        // Before the writes: four refusals close a task turn.
        assert_eq!(check("s", "tasks_read"), GateVerdict::Run);
        for tool in [
            "task_create",
            "workflow_propose",
            "workflow_test",
            "source_propose",
        ] {
            match check("s", tool) {
                GateVerdict::Refuse(reason) => assert!(
                    reason.contains("only in the owner's own conversations"),
                    "{tool}: {reason}"
                ),
                verdict => panic!("{tool} was not refused: {verdict:?}"),
            }
        }
    }

    // Given an owner's host where a session is a task turn (a delegated one)
    // When the gate is asked about the workflow tools at a dispatch and at a yield to the owner
    // Then the calls run, since the engine's execute grant is their authorization, and the yield
    //   is refused as for every other tool, and a dispatch leaves the call's id for its tool
    #[test]
    fn an_unattended_session_may_call_workflows_but_not_yield_to_the_owner() {
        let p = place();
        let files = Arc::new(Confinement::new(&p.root, std::slice::from_ref(&p.config)).unwrap());
        let gate = GrantGate::persona(
            Persona::Budget,
            Arc::new(crate::personas::Roster::builtin()),
            Some(Arc::clone(&files)),
        );
        files.open_task("delegated", Opening::default());
        let check = |point: GatePoint, tool: &str| {
            gate.check(&GateQuery {
                session: "delegated",
                agent: None,
                point,
                call_id: Some("noted-id"),
                tool,
                args: &json!({}),
                target: None,
            })
        };
        for tool in [
            "workflow_search",
            "workflow_call",
            "mcp__Workflow__classeur",
        ] {
            assert_eq!(check(GatePoint::Dispatch, tool), GateVerdict::Run, "{tool}");
            assert!(
                matches!(check(GatePoint::Yield, tool), GateVerdict::Refuse(_)),
                "{tool} yielded to an absent owner"
            );
        }
    }

    // Given an owner's host where a session is a task turn (delegated, of the board or
    //   scheduled)
    // When the gate is asked about the settings tools there, then in his own conversation
    // Then a Coordinator holding them is refused unattended and allowed with him
    #[test]
    fn the_settings_tools_run_only_in_the_owners_own_conversation() {
        let p = place();
        let files = Arc::new(Confinement::new(&p.root, std::slice::from_ref(&p.config)).unwrap());
        let gate = GrantGate::persona(
            Persona::Coordinator,
            Arc::new(crate::personas::Roster::builtin()),
            Some(Arc::clone(&files)),
        );
        files.open_task("delegated", Opening::default());
        for tool in crate::settings_tools::TOOLS
            .into_iter()
            .chain(crate::connections::TOOLS)
        {
            let check = |session: &str| {
                gate.check(&GateQuery {
                    session,
                    agent: None,
                    point: GatePoint::Dispatch,
                    call_id: Some("call"),
                    tool,
                    args: &json!({}),
                    target: None,
                })
            };
            assert!(
                matches!(check("delegated"), GateVerdict::Refuse(reason) if reason.contains("own conversations")),
                "{tool}"
            );
            assert_eq!(check("own"), GateVerdict::Run, "{tool}");
        }
    }
}

#[cfg(test)]
mod moved_tests {
    use super::*;

    // Given a task conversation of a persona
    // When its folder moves
    // Then it is still one under the new folder, those opened later included
    #[test]
    fn a_moved_folder_keeps_which_conversations_nobody_attends() {
        let dir = tempfile::tempdir().unwrap();
        let former = Confinement::new(dir.path(), &[]).unwrap();
        former.open_task("delegated", Opening::default());
        let other = tempfile::tempdir().unwrap();
        let mut moved = Confinement::new(other.path(), &[]).unwrap();
        moved.keep_sessions_of(&former);
        former.open_task("later", Opening::default());
        for session in ["delegated", "later"] {
            assert_eq!(moved.task(session), Some(Task::Running));
        }
        assert_eq!(moved.task("the owner's"), None);
    }
}
