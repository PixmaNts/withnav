//! Bosco's host tool gate: every action of a persona's session (a dispatch, a skill
//! read, a question to the owner, a saved rule) is checked against the persona's grants as they
//! are at that moment, by their exact wire names. The harness consults the gate under every
//! decision; the service's tool ceiling still decides what is offered to the model.
//!
//! A grant never installs a tool nor answers a permission question: it only lets a call the
//! harness would run anyway go on. A file tool (`read`, `grep`, `glob`, `write`, `edit`) is
//! checked on the target the harness bound it to as well ([`Confinement`]): never a protected
//! folder or a credential. Outside the persona's root every read goes on to the harness's
//! decision, and so does a write in a persona's turn; a workflow's write stops there.
//!
//! A persona's turns are guarded ([`ToolGate::guards`]): the decision lets every call run but the
//! dangerous ones ([`withnav_harness::permission::danger`]) and what a written rule stops.
//!
//! A task turn (a delegation, a task of the board, a scheduled one) is a conversation with nobody
//! there, whoever started it: [`crate::task_turns`] holds it, and the gate asks it first.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use bosco_core::confinement;
use bosco_core::execution::{Cut, EffectClass, PAUSE_BEFORE_AGAIN};
use withnav_harness::agent::host::{
    Finding, GatePoint, GateQuery, GateVerdict, Guarded, Refusal, RefusedBy, ToolCeiling, ToolGate,
};
use withnav_harness::bus::event::EventEnvelope;
use withnav_harness::permission::floor::{self, FloorContext, HostFolders};
use withnav_harness::tools::{ToolResult, path_key};

use withnav_harness::tools::secret::REQUEST_SECRET_TOOL;

use crate::personas::{FILE_TOOLS, OUTSIDE_TOOLS, Persona};
use crate::task_turns::{
    CANNOT_GO_ON, MAX_REFUSALS, Standing, TaskTurn, TaskTurns, command_of, may_have_acted,
};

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
/// Bosco's configuration, definitions and data, WithNav's, earlier folders). Paths
/// are resolved once, when the service is composed.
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
}

/// The harness tool that starts a built-in helper.
const HELPER: &str = "task";

/// What the decision would really accept after `by`. Nothing here may promise a way the judge
/// cannot verify, nor suggest reaching the same effect in pieces.
fn accepted(by: &RefusedBy) -> &'static str {
    match by {
        RefusedBy::Rule(_) => "what the rule does not forbid",
        RefusedBy::NoJudge | RefusedBy::UnreadableRules => "your file tools inside your folder",
        RefusedBy::Needs(_) => "what is not dangerous",
        _ => "reading or listing, or a change that deletes and overwrites nothing",
    }
}

/// A kind of dangerous action in the owner's words, by the name the harness and a saved
/// « Toujours » give it (`dangerFr` in the page's `chat-words.ts`).
pub(crate) fn danger_words(name: &str) -> String {
    let words = match name {
        "deletion" => "suppression",
        "disks" => "disques et volumes",
        "services" => "services et processus (arrêt et redémarrage de la machine compris)",
        "containers" => "conteneurs",
        "git_history" => "historique git",
        "system" => "système et paquets",
        "permissions" => "droits des fichiers",
        "data_out" => "envoi de données",
        "sensitive_files" => "fichiers sensibles",
        "database" => "base de données",
        tool if tool.starts_with("mcp__") => {
            let tool = bosco_core::display::tool_name(tool);
            return format!("l’outil {tool}, qui peut modifier quelque chose");
        }
        other => other,
    };
    words.to_owned()
}

/// The harness's reason as the owner reads it (`permissionReasonFr` in the page's
/// `chat-words.ts`); one it has no words for stays as it is.
pub(crate) fn reason_words(reason: &str) -> String {
    // The decision model's scores are for the trace, not for the owner.
    let reason = reason
        .split_once(" (scores: ")
        .map_or(reason, |(reason, _)| reason);
    if let Some(names) = reason.strip_prefix("this call is dangerous: ") {
        let names: Vec<String> = names.split(", ").map(danger_words).collect();
        return format!("Action à risque : {}.", names.join(", "));
    }
    match reason {
        "no permission rule covers this call" => {
            return "Aucune règle ne dit si cet appel est permis : à vous de décider.".to_owned();
        }
        "a permission rule asks for this call" => {
            return "Une de vos règles demande votre accord pour cet appel.".to_owned();
        }
        "this call needs your approval" => {
            return "Cet appel demande votre accord à chaque fois.".to_owned();
        }
        _ => {}
    }
    if let Some((target, _)) = reason.split_once(" is a credential; ") {
        return format!("{target} est un fichier secret : votre accord est demandé à chaque fois.");
    }
    if let Some((target, _)) = reason.split_once(" cannot be resolved, so ") {
        return format!(
            "{target} ne peut pas être vérifié : on ne sait pas quel fichier il désigne."
        );
    }
    if let Some((target, _)) = reason.split_once(" is WithNav's own ") {
        return format!(
            "{target} fait partie de la configuration ou de la base de Bosco : votre accord est demandé."
        );
    }
    if reason.starts_with("the file was changed after this was asked") {
        return "Le fichier a été modifié depuis la demande : autoriser maintenant remplacera son \
                contenu."
            .to_owned();
    }
    let again = reason
        .strip_suffix(" times in a row with the same arguments")
        .and_then(|rest| rest.split_once(" was called "));
    match again {
        Some((tool, times)) => format!(
            "« {tool} » est appelé pour la {times}e fois de suite avec les mêmes paramètres : la \
             réponse tourne peut-être en rond. « Une fois » laisse passer cet appel. « Refuser » \
             l’arrête, avec ceux prévus juste après lui."
        ),
        None => reason.to_owned(),
    }
}

/// What a call was about, for the owner to recognise it: its command, address or file.
fn named(args: &serde_json::Value) -> Option<&str> {
    command_of(args).or_else(|| args.get("path")?.as_str())
}

/// What the model reads for a refusal, and the reason the owner reads.
fn words(by: &RefusedBy) -> (String, String) {
    let (by_what, why, owner) = match by {
        RefusedBy::Rule(rule) => (
            "the owner's written rule",
            format!("the rule `{rule}` forbids it"),
            format!("votre règle « {rule} » l'interdit"),
        ),
        RefusedBy::Catastrophe(what) => (
            "the fixed floor",
            format!("it is {what}, which is never run"),
            "il détruirait le système ou un disque".to_owned(),
        ),
        RefusedBy::Needs(why) => (
            "the permission rules",
            format!("{why}, and nobody is here to allow it"),
            format!(
                "il lui fallait votre accord. {}",
                reason_words(why).trim_end_matches('.')
            ),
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

impl Confinement {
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
        })
    }

    /// What a shell line of this persona is asked before changing: the folders no file tool
    /// touches, its own excepted.
    fn folders(&self) -> HostFolders {
        HostFolders {
            protected: self.protected.clone(),
            own: self.canonical_root.clone(),
        }
    }

    /// The root the persona works in, resolved.
    pub fn canonical_root(&self) -> &Path {
        &self.canonical_root
    }

    /// Why the file call in `query` may not go on, if it may not. A file outside the root is
    /// read by anyone; `writes_outside` says whether it may be changed too: by a persona's
    /// turn, not by a workflow's.
    fn refusal(&self, query: &GateQuery<'_>, writes_outside: bool) -> Option<String> {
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
        if !writes || writes_outside || confinement::within(&path_key(target), &self.root_key) {
            return None;
        }
        Some(format!(
            "{} is outside the persona's working folder and the owner is not here to allow it",
            target.display()
        ))
    }
}

/// [`ToolGate::leaves_again`] of every gate of Bosco: [`EffectClass::may_leave_again`] decides.
fn pause_before_again(only_reads: bool, sent: u32) -> Option<Duration> {
    EffectClass::of_tool(only_reads)
        .may_leave_again(Cut::Silence, sent)
        .then_some(PAUSE_BEFORE_AGAIN)
}

/// A workflow's approved step is its grant, but not permission to escape its file root.
#[derive(Debug)]
pub(crate) struct WorkflowGate(pub Arc<Confinement>);

impl ToolGate for WorkflowGate {
    fn folders(&self) -> Option<HostFolders> {
        Some(self.0.folders())
    }

    fn check(&self, query: &GateQuery<'_>) -> GateVerdict {
        if query.point != GatePoint::Offer
            && FILE_TOOLS.contains(&query.tool)
            && let Some(reason) = self.0.refusal(query, false)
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

    fn leaves_again(&self, only_reads: bool, sent: u32) -> Option<Duration> {
        pause_before_again(only_reads, sent)
    }
}

/// What a served persona's gate holds besides its grants: where its file tools may act, and its
/// task turns, which a move of that folder leaves as they are.
#[derive(Debug, Clone)]
pub struct Served {
    pub files: Arc<Confinement>,
    pub tasks: Arc<TaskTurns>,
}

/// The gate of one composition: the persona its sessions act for, where its grants are read
/// and where it is served (none: every file call is refused), or none for the tool-less
/// profile, whose sessions may take no action at all.
#[derive(Debug)]
pub(crate) struct GrantGate {
    persona: Option<PersonaPolicy>,
}

/// The persona a gate acts for, where its grants are read and where it is served.
#[derive(Debug)]
struct PersonaPolicy {
    persona: Persona,
    grants: Arc<dyn PersonaGrants>,
    served: Option<Served>,
}

impl GrantGate {
    pub(crate) fn persona(
        persona: Persona,
        grants: Arc<dyn PersonaGrants>,
        served: Option<Served>,
    ) -> Arc<Self> {
        Arc::new(Self {
            persona: Some(PersonaPolicy {
                persona,
                grants,
                served,
            }),
        })
    }

    pub(crate) fn tool_less() -> Arc<Self> {
        Arc::new(Self { persona: None })
    }

    fn turns(&self) -> Option<&TaskTurns> {
        Some(&self.persona.as_ref()?.served.as_ref()?.tasks)
    }

    /// The task turn `session` is or was.
    fn task(&self, session: &str) -> Option<Arc<TaskTurn>> {
        self.turns()?.get(session)
    }
}

impl ToolGate for GrantGate {
    // Every turn of a persona runs what is not dangerous; a workflow's step has its own gate.
    fn guards(&self, session: &str, tool: &str) -> Option<Guarded> {
        self.persona.as_ref()?;
        Some(Guarded {
            attended: self.task(session).is_none(),
            own_tool: crate::workflow_tools::is_workflow_tool(tool),
        })
    }

    fn folders(&self) -> Option<HostFolders> {
        Some(self.persona.as_ref()?.served.as_ref()?.files.folders())
    }

    fn check(&self, query: &GateQuery<'_>) -> GateVerdict {
        let Some(policy) = &self.persona else {
            return GateVerdict::Refuse("this profile has no tool".into());
        };
        let task = self.task(query.session);
        if let Some(task) = &task {
            // The calls behind the refusal that spent the budget, in the same answer.
            if query.point != GatePoint::Offer && task.closed() {
                return GateVerdict::Refuse("the turn has ended".into());
            }
            if task.unanswered(query) {
                return GateVerdict::Refuse(
                    "this same call may already have been done and no answer came: do not \
                     repeat it; say that it must be checked"
                        .into(),
                );
            }
        }
        let mut verdict = policy.rights(query, task.as_ref().map(|task| task.standing()));
        if verdict == GateVerdict::Run && query.point == GatePoint::Dispatch {
            if task.is_none()
                && let Some(turns) = self.turns()
            {
                turns.departs(query);
            }
            if task.as_ref().is_some_and(|task| !task.departs(query)) {
                verdict =
                    GateVerdict::Refuse("the delegated tool call could not be recorded".into());
            } else if crate::workflow_tools::is_workflow_tool(query.tool) {
                crate::workflow_tools::note_dispatch(query.session, query.tool, query.call_id);
            }
        }
        // A call refused to a task turn is part of how its task ends. A rule being saved is no
        // call, nor is a skill the owner picks, which has no call id.
        if let Some(task) = &task
            && matches!(verdict, GateVerdict::Refuse(_))
            && query.point != GatePoint::SaveRule
            && query.call_id.is_some()
        {
            let why = "les droits ou le dossier du persona l'interdisent";
            task.refused(query.tool, named(query.args), why.to_owned(), false);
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
        let (said, owner) = words(&refusal.by);
        // Offered for him to run by hand only where he could have allowed it.
        let offered = refusal.asks && command_of(args).is_some();
        let had = self
            .task(session)
            .and_then(|task| task.refused(tool, named(args), owner, offered));
        let Some(had) = had else {
            // The owner's conversation: his question for a question, the reason for a denial.
            return (!refusal.asks)
                .then(|| format!("{said} Accepted instead: {}.", accepted(&refusal.by)));
        };
        if had > MAX_REFUSALS {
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

    fn leaves_again(&self, only_reads: bool, sent: u32) -> Option<Duration> {
        pause_before_again(only_reads, sent)
    }

    fn closed(&self, session: &str) -> bool {
        self.task(session).is_some_and(|task| task.closed())
    }

    fn summary(&self, tool: &str) -> Option<String> {
        let does = crate::persona_update::act_words(tool)?;
        Some(format!("Cet appel va {does}."))
    }

    fn tool_finished(&self, session: &str, call_id: &str, result: &ToolResult) {
        // PostCall's session is the same permission_session used by the dispatch gate.
        if let Some(task) = self.task(session) {
            task.finished(call_id, result);
        } else if let Some(turns) = self.turns() {
            turns.finished(session, call_id, result);
        }
    }

    fn unanswered_note(&self, tool: &str, only_reads: bool) -> Option<&'static str> {
        may_have_acted(tool, only_reads).then_some(
            "It may have been done: do not make this call again without checking that it was not",
        )
    }

    fn helper_finished(
        &self,
        caller: &str,
        tool: &str,
        args: &serde_json::Value,
        result: &ToolResult,
    ) {
        if let Some(turns) = self.turns() {
            turns.helper_finished(caller, tool, args, result);
        }
    }

    fn recall(&self, session: &str, events: &[EventEnvelope]) {
        if let Some(turns) = self.turns() {
            turns.recall(session, events);
        }
    }

    // A task turn has nobody to ask: `check` refuses it the same call.
    fn doubt(
        &self,
        session: &str,
        tool: &str,
        only_reads: bool,
        args: &serde_json::Value,
    ) -> Option<String> {
        // A read asks nothing: one cut before its answer is made again.
        (!only_reads && self.turns()?.unanswered(session, tool, args)).then(|| {
            "Cet appel a peut-être déjà été fait : il est parti une première fois et aucune \
             réponse n’est venue. Vérifiez avant. « Une fois » le refait, « Refuser » l’arrête."
                .to_owned()
        })
    }

    fn offers(&self, query: &GateQuery<'_>) -> bool {
        let Some(PersonaPolicy {
            persona,
            grants,
            served,
        }) = &self.persona
        else {
            return false;
        };
        let task = self.task(query.session).map(|task| task.standing());
        if session_refusal(served.is_some(), task, query).is_some() {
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

impl PersonaPolicy {
    /// Whether the persona may make this call, in the owner's conversation (`task` none) or in
    /// a task turn.
    fn rights(&self, query: &GateQuery<'_>, task: Option<Standing>) -> GateVerdict {
        let PersonaPolicy {
            persona,
            grants,
            served,
        } = self;
        let in_session = session_refusal(served.is_some(), task, query);
        // The workflow tools are in no persona definition: the engine's execute grant, read at
        // each call, decides, and a session registers them only for a persona holding one. The
        // session rules still apply (a delegated turn cannot yield to the owner), but a call is
        // allowed with the owner absent: an approved chain's rights are not asked again per
        // step, and the call writes as the persona. The gate hands the model's tool-call id to
        // the tool, which the harness does not.
        if crate::workflow_tools::is_workflow_tool(query.tool) {
            return match in_session {
                Some(reason) => GateVerdict::Refuse(reason),
                None => GateVerdict::Run,
            };
        }
        // The harness's own ceiling reads the names: a whole server's tools are `mcp__<id>__…`.
        let permitted = grants.granted(persona).and_then(|names| {
            Ok(ToolCeiling::OnlyWithServers {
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
        if let Some(reason) = in_session {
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
        if !FILE_TOOLS.contains(&query.tool) {
            return GateVerdict::Run;
        }
        let refusal = match served {
            None => Some(format!("{} has no working folder", persona.id())),
            Some(served) => served.files.refusal(query, true),
        };
        match refusal {
            None => GateVerdict::Run,
            Some(reason) => GateVerdict::Refuse(reason),
        }
    }
}

/// The refusal of `query` that follows from where the conversation runs and what the tool
/// reaches, before any argument: the one rule for the offer and the call-time gate alike.
fn session_refusal(
    has_folder: bool,
    task: Option<Standing>,
    query: &GateQuery<'_>,
) -> Option<String> {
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
    if OUTSIDE_TOOLS.contains(&query.tool) && task == Some(Standing::Running) {
        return None;
    }
    if OUTSIDE_TOOLS.contains(&query.tool)
        || crate::delegation::TOOLS.contains(&query.tool)
        // A helper's own conversation is not known as part of an unattended turn.
        || query.tool == HELPER
        || query.tool == crate::agent_work::AGENT_DELEGATE
        || crate::displays::tool::TOOLS.contains(&query.tool)
        || crate::note_runs::TOOLS.contains(&query.tool)
        || crate::settings_tools::TOOLS.contains(&query.tool)
        || crate::connections::TOOLS.contains(&query.tool)
    {
        // A shell or a fetch reaches past the persona's files, a delegation starts another
        // persona's turn, a drawing is for his eyes: only in the owner's own conversation. There the harness's permission
        // flow decides as it does in nav.
        if !has_folder || task.is_some() {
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
    use bosco_engine::{DelegationEnd, Engine};
    use serde_json::json;
    use std::sync::Mutex;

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
            only_reads: false,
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
        let (files, tasks) = served(Confinement::new(dir.path(), &[]).unwrap());
        let gate = GrantGate::persona(Persona::Bosco, Arc::new(Files), Some(files));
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
        tasks.open("task");
        let said = gate.refused("task", "bash", &json!({}), &asked).unwrap();
        assert!(said.contains("beyond what the goal asks"), "{said}");
    }

    // Given a task turn refused a write, a catastrophe and a dangerous command it could be allowed
    // When the task ends blocked
    // Then the file is named, and only what the owner could allow is offered to be run by him
    #[test]
    fn a_task_names_the_file_and_never_offers_what_is_never_run() {
        let dir = tempfile::tempdir().unwrap();
        let (files, tasks) = served(Confinement::new(dir.path(), &[]).unwrap());
        let gate = GrantGate::persona(Persona::Budget, Arc::new(Files), Some(files));
        let turn = tasks.open("task");
        let needs = Refusal {
            asks: true,
            by: RefusedBy::Needs("this call is dangerous: deletion".into()),
        };
        let never = Refusal {
            asks: false,
            by: RefusedBy::Catastrophe("a recursive deletion of /".into()),
        };
        gate.refused("task", "write", &json!({"path": "/etc/essai.conf"}), &needs);
        gate.refused("task", "bash", &json!({"command": "rm -rf /"}), &never);
        gate.refused("task", "bash", &json!({"command": "rm old"}), &needs);
        let end = DelegationEnd::Done {
            answer: "BLOQUÉ : à vous".into(),
            evidence: vec![],
        };
        let DelegationEnd::Blocked { reason, .. } = turn.settle("Budget", end, &str::to_owned)
        else {
            panic!("the task is not blocked");
        };
        assert!(reason.contains("write : /etc/essai.conf"), "{reason}");
        let (_, offered) = reason.split_once("lancez-les vous-même : ").unwrap();
        assert!(offered.starts_with("rm old"), "{offered}");
        assert!(!offered.contains("rm -rf /") && !offered.contains("/etc/essai.conf"));
    }

    /// A working task turn that ran `command`, without or with a result.
    fn ran(command: &str, result: Option<ToolResult>, answer: &str) -> DelegationEnd {
        let dir = tempfile::tempdir().unwrap();
        let (files, tasks) = served(Confinement::new(dir.path(), &[]).unwrap());
        let gate = GrantGate::persona(Persona::Bosco, Arc::new(Outside), Some(files));
        let task = tasks.open("task");
        let verdict = gate.check(&GateQuery {
            session: "task",
            agent: None,
            point: GatePoint::Dispatch,
            call_id: Some("c"),
            tool: "bash",
            only_reads: false,
            args: &serde_json::json!({ "command": command }),
            target: None,
        });
        assert_eq!(verdict, GateVerdict::Run);
        if let Some(result) = result {
            gate.tool_finished("task", "c", &result);
        }
        task.settle(
            "ops",
            DelegationEnd::Done {
                answer: answer.into(),
                evidence: vec![],
            },
            &|text| withnav_harness::permission::decisions::redact_text(text),
        )
    }

    // Given a command still running when its turn ends, carrying a token
    // Then it is kept with an unknown outcome and the token is not stored
    #[test]
    fn an_interrupted_command_is_kept_without_its_secrets() {
        let token = "ghp_abcdefghijklmnopqrstuvwxyz0123";
        for result in [None, Some(ToolResult::interrupted())] {
            let end = ran(&format!("curl -H {token} x"), result, "fait");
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
        let end = ran("ls", Some(result), "Je n'ai pas pu.");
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
        let gate = GrantGate::persona(Persona::Bosco, grants.clone(), None);
        assert_eq!(check(&gate, "task_create"), GateVerdict::Run);
        grants.revoked.lock().unwrap().insert("task_create".into());
        assert_eq!(
            check(&gate, "task_create"),
            GateVerdict::Refuse("not granted to bosco".into())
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

    /// What a persona served with `files` holds, and its task turns.
    fn served(files: Confinement) -> (Served, Arc<TaskTurns>) {
        let tasks = Arc::new(TaskTurns::default());
        let held = Served {
            files: Arc::new(files),
            tasks: Arc::clone(&tasks),
        };
        (held, tasks)
    }

    fn confined(place: &Place) -> (Served, Arc<TaskTurns>) {
        let protected = std::slice::from_ref(&place.config);
        served(Confinement::new(&place.root, protected).unwrap())
    }

    fn gate(place: &Place) -> Arc<GrantGate> {
        GrantGate::persona(Persona::Budget, Arc::new(Files), Some(confined(place).0))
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
                "bosco",
                bosco_engine::NewTask {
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
        let (files, tasks) = served(Confinement::new(&place.root, &[]).unwrap());
        let gate = GrantGate::persona(Persona::Budget, Arc::new(Reads), Some(files));
        tasks
            .open("delegated")
            .journal(engine.clone(), task.clone(), generation);
        let sample = place.root.join("sample.txt");
        std::fs::write(&sample, "sample").unwrap();
        let args = serde_json::json!({"path": sample});
        let check = |session, id, tool| {
            gate.check(&GateQuery {
                session,
                call_id: Some(id),
                tool,
                only_reads: matches!(tool, "read" | "fetch"),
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
            ("a", "mcp__test__lookup", ToolResult::ok("sent")),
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
                ("a".into(), "fetch".into(), true, Some("ok".into())),
                (
                    "a".into(),
                    "mcp__test__lookup".into(),
                    false,
                    Some("ok".into())
                ),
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
            only_reads: false,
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
    // When the owner's conversation, a task turn and a workflow's step call file tools on it
    // Then every read goes on to the harness's decision, and so does a persona's write; a
    //   step's write is refused
    #[test]
    fn outside_the_root_a_workflow_step_reads_and_never_writes() {
        let p = place();
        let outside = p.base.join("out/x.txt");
        for task in [false, true] {
            let (files, tasks) = confined(&p);
            if task {
                tasks.open("s");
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
                assert_eq!(verdict, GateVerdict::Run, "{task} {tool}");
                let step = WorkflowGate(confined(&p).0.files);
                let step = step.check(&GateQuery {
                    session: "s",
                    agent: None,
                    point: GatePoint::Dispatch,
                    call_id: None,
                    tool,
                    only_reads: tool == "read",
                    args: &json!({"path": outside}),
                    target: Some(&outside),
                });
                assert_eq!(refused(&step), tool == "write", "{tool}");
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
    // Then the gate lets them through in the first two, where the decision then judges each call
    #[test]
    fn the_shell_and_fetch_run_with_the_owner_or_in_a_running_task_turn() {
        let p = place();
        for (session, runs) in [("owner", true), ("task", true), ("over", false)] {
            let (files, tasks) = confined(&p);
            if session != "owner" {
                let task = tasks.open(session);
                if session == "over" {
                    let end = DelegationEnd::Done {
                        answer: "fait".into(),
                        evidence: vec![],
                    };
                    task.settle("budget", end, &str::to_owned);
                }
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
                        only_reads: false,
                        args: &json!({"command": "true", "url": "http://127.0.0.1/"}),
                        target: None,
                    })
                };
                assert_eq!(
                    check(GatePoint::Dispatch) == GateVerdict::Run,
                    runs,
                    "{session} {tool}"
                );
            }
        }
        let none = GrantGate::persona(Persona::Budget, Arc::new(Outside), None);
        assert!(refused(&none.check(&GateQuery {
            session: "s",
            agent: Some("budget"),
            point: GatePoint::Dispatch,
            call_id: None,
            tool: "bash",
            only_reads: false,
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
    // When Bosco's grant check is asked about the engine's writes and a read
    // Then the writes are refused before dispatch and the read runs
    #[test]
    fn an_unattended_session_in_the_owners_host_is_refused_the_engine_writes() {
        let p = place();
        let (files, tasks) = confined(&p);
        let gate = GrantGate::persona(
            Persona::Bosco,
            Arc::new(crate::personas::Roster::builtin()),
            Some(files),
        );
        let check = |session: &str, tool: &str| {
            gate.check(&GateQuery {
                session,
                agent: None,
                point: GatePoint::Dispatch,
                call_id: Some("c"),
                tool,
                only_reads: false,
                args: &json!({}),
                target: None,
            })
        };
        assert_eq!(check("owner", "task_create"), GateVerdict::Run);
        tasks.open("s");
        // Before the writes: four refusals close a task turn.
        assert_eq!(check("s", "tasks_read"), GateVerdict::Run);
        for tool in ["task_create", "workflow_propose", "workflow_test"] {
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
        let (files, tasks) = confined(&p);
        let gate = GrantGate::persona(
            Persona::Budget,
            Arc::new(crate::personas::Roster::builtin()),
            Some(files),
        );
        tasks.open("delegated");
        let check = |point: GatePoint, tool: &str| {
            gate.check(&GateQuery {
                session: "delegated",
                agent: None,
                point,
                call_id: Some("noted-id"),
                tool,
                only_reads: false,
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
    // Then Bosco holding them is refused unattended and allowed with him
    #[test]
    fn the_settings_tools_run_only_in_the_owners_own_conversation() {
        let p = place();
        let (files, tasks) = confined(&p);
        let gate = GrantGate::persona(
            Persona::Bosco,
            Arc::new(crate::personas::Roster::builtin()),
            Some(files),
        );
        tasks.open("delegated");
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
                    only_reads: false,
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

    // Given a running task turn, and the owner's own conversation
    // When the helper tool is offered in each
    // Then the turn is refused it and the conversation is not
    #[test]
    fn a_helper_starts_only_in_the_owners_own_conversation() {
        let args = json!({});
        let query = GateQuery {
            session: "s",
            agent: None,
            point: GatePoint::Dispatch,
            call_id: Some("call"),
            tool: HELPER,
            only_reads: false,
            args: &args,
            target: None,
        };
        let turn = session_refusal(true, Some(Standing::Running), &query);
        assert!(turn.is_some_and(|reason| reason.contains("own conversations")));
        assert_eq!(session_refusal(true, None, &query), None);
    }
}
