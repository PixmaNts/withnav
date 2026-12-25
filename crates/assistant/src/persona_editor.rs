//! The owner's editor of a conversational persona's definition, `<personas_dir>/<id>.md`.
//!
//! The file stays the only source: [`PersonaEditor::view`] reads it, and
//! [`PersonaEditor::save`] writes an edit there, checked by the same parser as a start
//! ([`crate::personas::parse_definition`]) and the same root and MCP checks, then installs it.
//! An edit refused anywhere leaves the file and the running services as they were.
//!
//! A saved edit is in effect at once: `name` is only what the owner reads; every other field
//! reaches the gates, new conversations and, from their next message, the open ones
//! ([`withnav_harness::session::Service::replace_composition`]), a changed `mcp` with its
//! servers connected beside those in service and a changed `root` with the persona's
//! conversations following it. A turn under way ends with what it had; a revoked grant is
//! refused at its next action ([`crate::persona_host::LiveRoster`]). A file edited by hand is
//! reported in `pending_restart` until the next save or start reads it.
//!
//! An MCP server is granted by exact tool names (`mcp`) or whole (`mcp_servers`): whole admits
//! every tool it offers, including tools it adds later, through the harness's own admission
//! (`ToolScope::add_configured`, `ToolCeiling::OnlyWithServers`) and the persona's gate; a
//! list of names stays exact, even when it names every tool offered today. What each declared
//! server offers is read by the owner's catalogue ([`Catalog`]), a manager of its own that no
//! session is given, started at the editor's first read.
//!
//! An edit names the revision it was made on (the SHA-256 of the file's bytes): a file changed
//! since, by another edit or by hand, refuses it rather than overwriting the newer content.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use withnav_harness::agent::definitions::{AgentAccess, AgentDefinition};

use crate::persona_host::HostCore;
use crate::personas::{
    Definition, DefinitionError, McpGrant, Persona, TOOL_GROUPS, ToolGroup, definition_file,
    parse_definition, refusal,
};

/// What the role is, for the owner: the persona's contract, the first system message of each
/// of its sessions. The rule the host adds is not part of it.
const ROLE_NOTE: &str = "The persona's contract: the first system message of its new \
conversations. The host's own rules (asking the owner before a consequential action) are added \
apart and are not edited here.";

/// What granting `fetch` means.
const WEB_NOTE: &str = "fetch reads any http(s) address, local networks included, through the \
same permission flow as nav. In the owner's conversations it may run or ask him on a card, which \
allows that one call. It also runs without him in delegated work and tasks, each call judged by \
his rules then by the Decision model; without that model only his rules let one run. Web search \
is an MCP server's tool, granted per server below.";

/// What granting the shell means.
const SHELL_NOTE: &str = "bash runs any command, starting in the persona's folder, Python \
included (python3), with the owner's account: it is not confined to the folder and not a \
sandbox. In the owner's conversations it may run or ask him on a card, which allows that one \
call. It also runs without him in delegated work and tasks, each command judged by his rules \
then by the Decision model; without that model only his rules let one run. Bosco's own \
credentials are not passed to it. The python skill comes with bash for a persona also granted \
skill (in Agentic).";
const MEMORY_NOTE: &str = "memory_remember lets the persona write down a fact the owner asks it \
to remember in the owner's conversation, for its next conversations, only while its memory is \
on. Its facts show as written by the persona; the owner removes them in Memory.";
const AUTO_TASKS_NOTE: &str = "When on, the persona works by itself on the ordinary tasks \
assigned to it that the owner or the Coordinator created, and on a workflow's task only when the \
workflow's approved definition asked for an automatic start; each task runs one unattended model \
turn, which may incur charges.";
const WORKFLOW_NOTES_NOTE: &str = "workflow_run_note runs one approved, enabled workflow \
subscribed to owner.note@1 on one note the owner asks the Coordinator to send it, in the owner's \
conversations only; a card for it allows that one call. It never activates a workflow.";
const MISSIONS_NOTE: &str = "mission_draft prepares a scheduled mission (a persona, a goal, \
once or repeated) checked as the owner's save checks it, for the owner to review and save; it \
schedules nothing. missions_read lists the owner's missions and their last task. Only the \
owner's save schedules a mission, and each firing then runs a model turn.";
const DELEGATION_NOTE: &str = "persona_delegate hands one goal to another persona from the \
owner's conversations with the Coordinator: that persona's turn runs now, as itself (its model, \
tools, memory and folder), and its answer comes back. The owner is not in that conversation: it \
gets no engine write and no question to the owner. Its shell and fetch run without him, each call \
judged by his rules then by the Decision model; a call that would need his approval is refused \
with its reason, and it tries another way or reports blocked. Each delegation is a task on the board.";

/// The editor of the definitions of one running host.
#[derive(Clone)]
pub struct PersonaEditor {
    core: Arc<HostCore>,
}

/// A refused read or edit.
#[derive(Debug, thiserror::Error)]
pub enum EditError {
    /// The edit is not valid: `field` names the edit's field (`role`, `tools/files`, `mcp`…).
    #[error("{field}: {message}")]
    Invalid { field: String, message: String },
    /// The file changed since the revision the edit was made on.
    #[error("the definition changed since it was read; read it again")]
    Changed,
    /// A new persona's id is taken: a persona or a file has it.
    #[error("a persona with this id already exists")]
    Exists,
    /// The file on disk is not a valid definition; the host keeps running the one it has.
    #[error("{0}")]
    OnDisk(DefinitionError),
    #[error("{0}")]
    Io(String),
}

impl EditError {
    fn invalid(field: &str, message: impl Into<String>) -> Self {
        Self::Invalid {
            field: field.to_owned(),
            message: message.into(),
        }
    }
}

/// `GET /api/v1/personas/{persona}/definition`, and the answer to a saved edit.
#[derive(Debug, Serialize)]
pub struct DefinitionView {
    pub persona: String,
    /// The displayed name; `null` shows the id. The id never changes: conversations, tasks,
    /// rights, workflows and Telegram topics name the persona by it.
    pub name: Option<String>,
    /// The definition file.
    pub file: PathBuf,
    /// The revision an edit must name: `sha256:<hex>` of the file's bytes.
    pub revision: String,
    pub description: String,
    /// The file's body: the persona's contract, markdown.
    pub role: String,
    pub role_note: &'static str,
    pub model: ModelView,
    /// `full` or `read-only`.
    pub access: &'static str,
    pub root: RootView,
    /// The native tools, by group, in the order the owner sees them.
    pub tools: Vec<GroupView>,
    pub mcp: McpView,
    /// Fields a hand edit of the file holds that the running host does not apply yet.
    pub pending_restart: Vec<&'static str>,
    /// Whether new conversations read the persona's remembered facts
    /// (`/api/v1/personas/{persona}/memory`); off keeps them.
    pub memory: bool,
    /// Whether the persona runs the ordinary tasks assigned to it that the owner or the
    /// Coordinator created; off by default.
    pub auto_tasks: bool,
    /// The persona's own concurrent automatic-task limit; `null` inherits the global default.
    pub auto_tasks_concurrent: Option<usize>,
    /// The persona's own UTC-hour automatic-start limit; `null` inherits the global default.
    pub auto_tasks_per_hour: Option<usize>,
    /// What turning automatic tasks on does, for the owner.
    pub auto_tasks_note: &'static str,
    /// Whether a « Décision » model is set to judge a command run without the owner.
    pub decision_model: bool,
    /// For a saved edit: the changed fields, by when they apply. Absent on a read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applied: Option<Applied>,
    /// Whether only the persona's model may read what it reads.
    pub only_model: bool,
    /// The outside agents granted, and every declared one. Empty for a persona that may not
    /// be granted any.
    pub agents: Vec<String>,
    pub declared_agents: Vec<AgentChoice>,
    /// Who reads what the persona reads, and what does not run, with today's settings.
    pub readers: crate::persona_readers::Readers,
    /// What a save could not put in service, and why; the former connection stays.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) not_in_service: Vec<crate::persona_host::NotInService>,
}

/// One declared outside agent, as the owner ticks it.
#[derive(Debug, Serialize)]
pub struct AgentChoice {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

#[derive(Debug, Serialize)]
pub struct ModelView {
    /// The definition's `model`, the one this editor changes.
    pub configured: Option<String>,
    /// `config.json`'s `agents.<id>.model`: it wins over `configured` and is not changed here.
    pub assignment: Option<String>,
    /// The model of `config.json`'s default agent, used when neither of the above is set.
    pub default_agent: Option<String>,
    /// The model the assistant was started with for every persona (`--model`), if any.
    pub host_override: Option<String>,
    /// What a new conversation starts with, unless it picks a model itself.
    pub effective: Option<String>,
    /// Where `effective` comes from: `host`, `assignment`, `definition`, `default_agent`, or
    /// `unassigned`.
    pub source: &'static str,
    /// Where the models a definition may name are listed.
    pub options: String,
}

#[derive(Debug, Serialize)]
pub struct RootView {
    /// The definition's `root`; `null` works in `default`.
    pub configured: Option<PathBuf>,
    pub default: PathBuf,
    /// The folder the running host's conversations of this persona work in.
    pub running: PathBuf,
}

#[derive(Debug, Serialize)]
pub struct GroupView {
    pub id: &'static str,
    /// Granted whole (`groups:` in the file): every member, later ones included.
    pub whole: bool,
    /// Whether this persona may be granted the group whole.
    pub whole_allowed: bool,
    pub tools: Vec<ToolView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct ToolView {
    pub name: String,
    pub granted: bool,
    /// Whether this persona may be granted it; `reason` says why not.
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct McpView {
    /// Every server the persona is granted a tool of or `persona-mcp.json` declares, by id.
    pub servers: Vec<ServerView>,
    /// Why the declarations could not be read, when they could not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ServerView {
    pub id: String,
    /// Declared in `persona-mcp.json`: without it a granted tool is unavailable.
    pub declared: bool,
    /// The server's state in the persona's running service, when it was started there.
    pub state: Option<String>,
    /// The tools granted by exact original name; empty when the server is granted whole.
    pub granted: Vec<String>,
    /// Granted whole: every tool the server offers, including tools it adds later.
    pub whole: bool,
    /// The original names of the tools the server offers now, granted or not, as the owner's
    /// catalogue read them; `null` when the server cannot be reached (granted names are kept).
    pub offered: Option<Vec<String>>,
}

/// The fields a saved edit changed, by when they apply.
#[derive(Debug, Default, Serialize)]
pub struct Applied {
    /// In effect already.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub now: Vec<&'static str>,
    /// In effect in every conversation, the open ones from their next message.
    pub next_message: Vec<&'static str>,
}

/// `POST /api/v1/personas/{persona}/update`: the owner's answer to what an update brings.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateAnswer {
    pub revision: String,
    /// Give (`true`) or decline (`false`) what is named.
    pub take: bool,
    #[serde(default)]
    pub tools: Vec<String>,
    /// The `digest` of the proposed role, when the answer is about it.
    #[serde(default)]
    pub role: Option<String>,
}

/// `PUT /api/v1/personas/{persona}/definition`: the whole editable definition, every field
/// required, and the revision it was made on.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DefinitionEdit {
    pub revision: String,
    /// Sets the displayed name; `null` or blank shows the id, absent keeps it as it is.
    #[serde(
        default,
        deserialize_with = "present_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub name: Option<Option<String>>,
    pub description: String,
    pub role: String,
    /// `null` names no model.
    #[serde(deserialize_with = "nullable")]
    pub model: Option<String>,
    pub access: String,
    /// `null` works in the default root.
    #[serde(deserialize_with = "nullable")]
    pub root: Option<PathBuf>,
    /// Every group of [`TOOL_GROUPS`], once.
    pub tools: Vec<GroupEdit>,
    /// The exact MCP grants, per server.
    pub mcp: Vec<ServerEdit>,
    /// The outside agents the persona may entrust work to; absent keeps them as they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents: Option<Vec<String>>,
    /// Turns the persona's memory on or off; absent keeps it as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<bool>,
    /// Turns automatic tasks on or off; absent keeps it as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_tasks: Option<bool>,
    /// Turns "only this model" on or off; absent keeps it as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_model: Option<bool>,
    /// Sets the persona's concurrent automatic-task limit; `null` inherits the global default,
    /// absent keeps it as it is. A signed integer is read so negatives reach the field's
    /// range refusal instead of failing body deserialization.
    #[serde(
        default,
        deserialize_with = "present_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub auto_tasks_concurrent: Option<Option<i64>>,
    /// Sets the persona's UTC-hour automatic-start limit; `null` inherits the global default,
    /// absent keeps it as it is. A signed integer is read so negatives reach the field's
    /// range refusal instead of failing body deserialization.
    #[serde(
        default,
        deserialize_with = "present_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub auto_tasks_per_hour: Option<Option<i64>>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GroupEdit {
    pub group: String,
    /// Grant the group whole; `granted` is then ignored.
    pub whole: bool,
    pub granted: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ServerEdit {
    pub server: String,
    /// Grant the server whole; absent keeps the server's current mode. `tools` is then ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whole: Option<bool>,
    pub tools: Vec<String>,
}

/// The owner's catalogue of the declared MCP servers: a manager of its own, admitting every
/// tool each server offers so their names can be listed. No session is given it, so a model
/// never reaches a tool through it.
pub(crate) struct Catalog {
    manager: Arc<withnav_harness::mcp::McpManager>,
    /// The declarations it was started from: a changed file starts a new catalogue.
    declarations: String,
    started: std::time::Instant,
}

impl Catalog {
    /// The tools of every server that is ready now.
    pub(crate) fn tools(&self) -> Vec<withnav_harness::mcp::McpTool> {
        self.manager.snapshot()
    }

    pub(crate) async fn close(self) {
        self.manager.shutdown().await;
    }
}

/// How long a first read waits for the catalogue's servers to answer.
const CATALOG_WAIT: std::time::Duration = std::time::Duration::from_secs(3);
/// How long a catalogue with a failed server is kept before it is started again.
const CATALOG_RETRY: std::time::Duration = std::time::Duration::from_secs(30);

/// A field that must be present, `null` included: an edit that forgets it is malformed rather
/// than a silent removal.
fn nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

/// A field whose absence keeps the current setting while an explicit `null` clears it: the
/// outer `Option` says `null` was written, the inner one holds the value. A number that does
/// not fit the bound is still read and refused by the edit's own field check.
pub(crate) fn present_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// The revision a new persona's edit names: there is no file yet.
pub const NEW: &str = "new";

/// The definition a new persona's edit is applied to: nothing but what the edit says.
const BLANK: &str = "---\n---\nnew persona\n";

/// An edit checked against the file, ready to write.
struct Prepared {
    file: PathBuf,
    rendered: String,
    before: Definition,
    after: Definition,
    roster: crate::personas::Roster,
}

/// A persona file's change, checked and not yet written.
pub(crate) struct Staged {
    pub(crate) file: PathBuf,
    pub(crate) before: String,
    pub(crate) after: String,
    roster: crate::personas::Roster,
}

struct ModelBatch {
    editor: PersonaEditor,
    _guard: tokio::sync::OwnedMutexGuard<()>,
    roster: crate::personas::Roster,
    files: assistant_engine::ports::admin::PersonaEdits,
    changed: Vec<Persona>,
}

impl assistant_engine::ports::admin::PersonaEditBatch for ModelBatch {
    fn files(&self) -> &assistant_engine::ports::admin::PersonaEdits {
        &self.files
    }
    fn publish(self: Box<Self>) {
        self.editor.publish_roster(self.roster, self.changed.iter());
    }
}

/// The answer to a created persona: it is served at once.
#[derive(Debug, Serialize)]
pub struct Created {
    pub persona: String,
    pub file: PathBuf,
    pub revision: String,
    pub created: bool,
}

impl DefinitionView {
    /// This definition as an edit on its revision that changes nothing: what a draft changes
    /// starting from, every setting the owner did not ask to change kept as it is.
    pub fn as_edit(&self) -> DefinitionEdit {
        DefinitionEdit {
            revision: self.revision.clone(),
            name: None,
            description: self.description.clone(),
            role: self.role.clone(),
            model: self.model.configured.clone(),
            access: self.access.to_owned(),
            root: self.root.configured.clone(),
            tools: self
                .tools
                .iter()
                .map(|group| GroupEdit {
                    group: group.id.to_owned(),
                    whole: group.whole,
                    granted: group
                        .tools
                        .iter()
                        .filter(|t| t.granted && !group.whole)
                        .map(|t| t.name.clone())
                        .collect(),
                })
                .collect(),
            mcp: self
                .mcp
                .servers
                .iter()
                .filter(|s| s.whole || !s.granted.is_empty())
                .map(|s| ServerEdit {
                    server: s.id.clone(),
                    whole: Some(s.whole),
                    tools: s.granted.clone(),
                })
                .collect(),
            agents: None,
            memory: None,
            auto_tasks: None,
            auto_tasks_concurrent: None,
            auto_tasks_per_hour: None,
            only_model: None,
        }
    }
}

/// An edit creating a persona: what `create` says, every tool group listed and nothing granted.
pub fn blank_edit(description: &str, role: &str) -> DefinitionEdit {
    DefinitionEdit {
        revision: NEW.to_owned(),
        name: None,
        description: description.to_owned(),
        role: role.to_owned(),
        model: None,
        access: "full".to_owned(),
        root: None,
        tools: TOOL_GROUPS
            .iter()
            .map(|group| GroupEdit {
                group: group.id.to_owned(),
                whole: false,
                granted: Vec::new(),
            })
            .collect(),
        mcp: Vec::new(),
        agents: None,
        memory: None,
        auto_tasks: None,
        auto_tasks_concurrent: None,
        auto_tasks_per_hour: None,
        only_model: None,
    }
}

impl HostCore {
    /// The model `persona` answers with now, and where it comes from.
    pub(crate) fn model_view(&self, persona: &Persona, definition: &Definition) -> ModelView {
        let settings = withnav_harness::settings::load(&self.dirs.config_dir).ok();
        let assigned = |agent: &str| {
            settings
                .as_ref()
                .and_then(|s| s.agent_assignment(agent).ok().flatten())
                .map(|a| a.model)
        };
        let assignment = assigned(persona.id());
        let default_agent = settings
            .as_ref()
            .and_then(|s| s.default_agent().ok().map(str::to_owned))
            .and_then(|agent| assigned(&agent));
        let configured = definition.agent.model.clone();
        let host_override = self.model.clone();
        let (effective, source) = [
            (&host_override, "host"),
            (&assignment, "assignment"),
            (&configured, "definition"),
            (&default_agent, "default_agent"),
        ]
        .into_iter()
        .find_map(|(model, source)| model.clone().map(|m| (Some(m), source)))
        .unwrap_or((None, "unassigned"));
        ModelView {
            configured,
            assignment,
            default_agent,
            host_override,
            effective,
            source,
            options: format!("/api/v1/personas/{}/models", persona.id()),
        }
    }
}

/// The fields of an edit, in the order they are reported.
const FIELDS: [&str; 14] = [
    "name",
    "description",
    "role",
    "model",
    "access",
    "tools",
    "mcp",
    "agents",
    "root",
    "memory",
    "auto_tasks",
    "auto_tasks_concurrent",
    "auto_tasks_per_hour",
    "only_model",
];

impl PersonaEditor {
    pub(crate) fn new(core: Arc<HostCore>) -> Self {
        Self { core }
    }

    /// `persona`'s definition as its file holds it now.
    ///
    /// # Errors
    /// A file that cannot be read or is no longer a valid definition.
    pub async fn view(&self, persona: &Persona) -> Result<DefinitionView, EditError> {
        let offers = self.offers().await;
        let (text, revision) = self.read(persona)?;
        let file = self.file(persona);
        let definition = parse_definition(persona, &file, &text).map_err(EditError::OnDisk)?;
        Ok(self.render_view(persona, file, revision, &definition, &offers, None))
    }

    /// What each declared MCP server offers now, by server id; a server that cannot be reached
    /// is absent. The first call starts the catalogue and waits for it a moment; a changed
    /// `persona-mcp.json`, or a failed server after a while, starts it again.
    pub(crate) async fn offers(&self) -> BTreeMap<String, Vec<String>> {
        let mut catalog = self.core.catalog.lock().await;
        let config = &self.core.dirs.config_dir;
        let current = std::fs::read_to_string(config.join(crate::persona_mcp::FILE)).ok();
        let stale = catalog.as_ref().is_none_or(|c| {
            current.as_deref().unwrap_or_default() != c.declarations
                || (c.started.elapsed() > CATALOG_RETRY
                    && c.manager.statuses().iter().any(|s| s.state == "failed"))
        });
        if stale {
            if let Some(old) = catalog.take() {
                old.close().await;
            }
            let Ok((scope, declarations)) = crate::persona_mcp::catalog_scope(config) else {
                // The view reports the file's error; nothing is listed.
                return BTreeMap::new();
            };
            let manager = withnav_harness::mcp::McpManager::start_tool_scope(scope);
            let _ = tokio::time::timeout(CATALOG_WAIT, manager.wait_until_settled()).await;
            *catalog = Some(Catalog {
                manager,
                declarations,
                started: std::time::Instant::now(),
            });
        }
        catalog
            .as_ref()
            .map(|c| c.manager.offered_tools())
            .unwrap_or_default()
    }

    /// Checks `edit` as `persona`'s definition, writes it in place of the file, and puts it
    /// in service; see the module documentation.
    ///
    /// # Errors
    /// An invalid edit, a file changed since `edit.revision`, or a failed write; the file and
    /// the running services are then unchanged.
    pub async fn save(
        &self,
        persona: &Persona,
        edit: DefinitionEdit,
    ) -> Result<DefinitionView, EditError> {
        let offers = self.offers().await;
        let edits = self.core.edits.lock().await;
        self.save_held(edits, persona, edit, offers).await
    }

    /// [`Self::save`] for a caller that already holds [`HostCore::edits`].
    async fn save_held(
        &self,
        _edits: tokio::sync::MutexGuard<'_, ()>,
        persona: &Persona,
        edit: DefinitionEdit,
        offers: BTreeMap<String, Vec<String>>,
    ) -> Result<DefinitionView, EditError> {
        let Prepared {
            file,
            rendered,
            before,
            after,
            roster,
        } = self.prepare(persona, &edit, &offers)?;
        write_atomically(&file, rendered.as_bytes()).map_err(|e| EditError::Io(e.to_string()))?;
        crate::persona_update::saved(&self.core.dirs.config_dir, persona, [&before, &after]);
        let roster = Arc::new(roster);
        self.core.live.set(Arc::clone(&roster));
        let mut not_in_service = Vec::new();
        if let Err(error) = self.core.move_root(&roster, persona).await {
            not_in_service.push(crate::persona_host::NotInService {
                persona: persona.id().to_owned(),
                server: None,
                why: error.to_string(),
                kept_former: true,
            });
        }
        if let Some(root) = self.core.root(persona)
            && let Err(error) =
                crate::persona_host::resync_skills(&self.core.dirs, persona, &after, &root)
        {
            tracing::warn!(persona = persona.id(), %error, "shipped skills not updated");
        }
        not_in_service.extend(
            self.core
                .put_in_service(_edits, std::slice::from_ref(persona))
                .await,
        );
        let mut applied = Applied::default();
        for field in FIELDS {
            if differs(field, &before, &after) {
                if field == "name" {
                    applied.now.push(field);
                } else {
                    applied.next_message.push(field);
                }
            }
        }
        if before.auto_tasks != after.auto_tasks
            || before.auto_tasks_concurrent != after.auto_tasks_concurrent
            || before.auto_tasks_per_hour != after.auto_tasks_per_hour
        {
            self.core.engine.notify_board_changed();
        }
        let mut view = self.render_view(
            persona,
            file,
            digest(rendered.as_bytes()),
            &after,
            &offers,
            Some(applied),
        );
        view.not_in_service = not_in_service;
        Ok(view)
    }

    /// What this version's default definitions bring to the built-in personas.
    pub(crate) async fn updates(&self) -> Result<Vec<crate::persona_update::Update>, EditError> {
        let _edits = self.core.edits.lock().await;
        let personas: Vec<Persona> = self.core.live.current().personas().cloned().collect();
        crate::persona_update::updates(
            &self.core.dirs.config_dir,
            &self.core.dirs.personas_dir,
            &personas,
        )
        .map_err(|e| EditError::Io(e.to_string()))
    }

    /// The owner's answer to an update, made on the definition of revision `answer.revision`:
    /// what he takes is saved like any edit, in effect at once; what he answered for is not
    /// proposed again.
    pub(crate) async fn answer_update(
        &self,
        persona: &Persona,
        answer: UpdateAnswer,
    ) -> Result<(), EditError> {
        if !crate::persona_update::ships(persona, &answer.tools) {
            return Err(EditError::invalid(
                "tools",
                "not a tool of this persona's default definition",
            ));
        }
        let offers = self.offers().await;
        let edits = self.core.edits.lock().await;
        let (text, revision) = self.read(persona)?;
        if revision != answer.revision {
            return Err(EditError::Changed);
        }
        // Only what is still offered now: another page may have answered meanwhile.
        let config = &self.core.dirs.config_dir;
        let io = |e: std::io::Error| EditError::Io(e.to_string());
        let open = crate::persona_update::updates(
            config,
            &self.core.dirs.personas_dir,
            std::slice::from_ref(persona),
        )
        .map_err(io)?
        .pop();
        let offered = |tool: &String| {
            open.as_ref()
                .is_some_and(|u| u.rights.iter().any(|right| &right.tool == tool))
        };
        if !answer.tools.iter().all(offered) {
            return Err(EditError::Changed);
        }
        let role = match &answer.role {
            None => None,
            Some(named) => Some(
                open.as_ref()
                    .and_then(|u| u.role.as_ref())
                    .filter(|role| &role.digest == named)
                    .ok_or(EditError::Changed)?,
            ),
        };
        if answer.take && role.is_some_and(|role| role.edited) {
            return Err(EditError::invalid(
                "role",
                "the role was edited by the owner: it is never replaced",
            ));
        }
        // Recorded first and taken back if the save fails: rights are never given by an answer
        // that is then reported as refused.
        let before = crate::persona_update::load(config).map_err(io)?;
        let digest = role.map(|role| role.digest.as_str());
        crate::persona_update::answered(config, persona, &answer.tools, digest).map_err(io)?;
        if !answer.take {
            return Ok(());
        }
        let file = self.file(persona);
        let definition = parse_definition(persona, &file, &text).map_err(EditError::OnDisk)?;
        let mut edit = self
            .render_view(persona, file, revision, &definition, &offers, None)
            .as_edit();
        for group in &mut edit.tools {
            if group.whole {
                continue;
            }
            let of_group = |tool: &&String| ToolGroup::of(tool).id == group.group;
            for tool in answer.tools.iter().filter(of_group) {
                if !group.granted.contains(tool) {
                    group.granted.push(tool.clone());
                }
            }
        }
        if let Some(role) = role {
            edit.role = role.proposed.clone();
        }
        if let Err(error) = self.save_held(edits, persona, edit, offers).await {
            if let Err(undo) = crate::persona_update::store(config, &before) {
                tracing::warn!(persona = persona.id(), %undo, "the answer stays recorded");
            }
            return Err(error);
        }
        Ok(())
    }

    fn publish_roster<'a>(
        &self,
        roster: crate::personas::Roster,
        personas: impl Iterator<Item = &'a Persona>,
    ) {
        let roster = Arc::new(roster);
        self.core.live.set(Arc::clone(&roster));
        for persona in personas {
            if let Some(service) = self.core.service(persona) {
                service.replace_composition(self.core.composition(&roster, persona));
            }
        }
    }

    pub(crate) async fn prepare_model_batch(
        self,
        from: &str,
        to: &str,
        restore: Option<&assistant_engine::ports::admin::PersonaEdits>,
    ) -> Result<impl assistant_engine::ports::admin::PersonaEditBatch + use<>, String> {
        let offers = self.offers().await;
        let core = self.core.clone();
        let guard = core.edits.clone().lock_owned().await;
        let mut roster = (*core.live.current()).clone();
        let mut files = assistant_engine::ports::admin::PersonaEdits::new();
        let mut changed = Vec::new();
        // The whole roster, as the model's usage reads it: a persona the host opened no service
        // for still runs on the old model at its next start, so skipping it would report it
        // changed and leave it behind.
        let served: Vec<Persona> = roster.personas().cloned().collect();
        for persona in &served {
            let id = persona.id();
            let old = restore.and_then(|edits| edits.get(id));
            if restore.is_some() && old.is_none() || restore.is_none() && from == to {
                continue;
            }
            let result = (|| {
                let (text, revision) = self.read(persona)?;
                let file = self.file(persona);
                let before = parse_definition(persona, &file, &text).map_err(EditError::OnDisk)?;
                let model = if let Some((previous, expected)) = old {
                    if text.as_bytes() != expected {
                        return Err(EditError::Changed);
                    }
                    let previous =
                        std::str::from_utf8(previous).map_err(|e| EditError::Io(e.to_string()))?;
                    parse_definition(persona, &file, previous)
                        .map_err(EditError::OnDisk)?
                        .agent
                        .model
                } else {
                    if before.agent.model.as_deref() != Some(from) {
                        return Ok(None);
                    }
                    Some(to.to_owned())
                };
                let mut edit = self
                    .render_view(persona, file, revision, &before, &offers, None)
                    .as_edit();
                edit.model = model;
                let prepared = self.prepare(persona, &edit, &offers)?;
                let next = old.map_or_else(
                    || prepared.rendered.into_bytes(),
                    |(previous, _)| previous.clone(),
                );
                Ok(Some((text.into_bytes(), next, prepared.after)))
            })()
            .map_err(|error| format!("{id}: {error}"))?;
            if let Some((before, after, definition)) = result {
                files.insert(id.to_owned(), (before, after));
                roster.replace(persona, definition);
                changed.push(persona.clone());
            }
        }
        if let Some(restore) = restore
            && let Some(id) = restore.keys().find(|id| !files.contains_key(*id))
        {
            return Err(format!("{id}: the persona is no longer in the roster"));
        }
        Ok(ModelBatch {
            editor: self,
            _guard: guard,
            roster,
            files,
            changed,
        })
    }

    /// What [`Self::save`] would write for `edit`, checked as it checks it; nothing is written.
    fn prepare(
        &self,
        persona: &Persona,
        edit: &DefinitionEdit,
        offers: &BTreeMap<String, Vec<String>>,
    ) -> Result<Prepared, EditError> {
        let (text, revision) = self.read(persona)?;
        if edit.revision != revision {
            return Err(EditError::Changed);
        }
        let file = self.file(persona);
        let before = parse_definition(persona, &file, &text).map_err(EditError::OnDisk)?;
        let header_keys = AgentDefinition::header_keys(&text)
            .map_err(|e| EditError::OnDisk(definition_error(&file, e)))?;
        self.prepare_from(persona, file, before, &header_keys, edit, offers)
    }

    fn prepare_from(
        &self,
        persona: &Persona,
        file: PathBuf,
        before: Definition,
        header_keys: &std::collections::BTreeSet<String>,
        edit: &DefinitionEdit,
        offers: &BTreeMap<String, Vec<String>>,
    ) -> Result<Prepared, EditError> {
        let rendered = self.render_edit(persona, &before, header_keys, edit, offers)?;
        let after = parse_definition(persona, &file, &rendered).map_err(field_error)?;
        faithful(&after, edit)?;
        let mut roster = (*self.core.live.current()).clone();
        roster.replace(persona, after.clone());
        roster
            .check_roots_below(
                &self.core.dirs,
                &self.core.withnav,
                self.core.boundary.as_deref(),
            )
            .map_err(field_error)?;
        Ok(Prepared {
            file,
            rendered,
            before,
            after,
            roster,
        })
    }

    /// The persona `id` an edit would create, or why it cannot: a valid id that names no
    /// persona of the host and no file yet ([`Persona::custom`]).
    fn new_persona(&self, id: &str) -> Result<(Persona, PathBuf), EditError> {
        let persona = Persona::custom(id).map_err(|why| EditError::invalid("persona", why))?;
        let marker = crate::personas::deletion_marker(&self.core.dirs.personas_dir, id);
        if std::fs::symlink_metadata(marker).is_ok() {
            return Err(EditError::invalid(
                "persona",
                format!(
                    "a deletion of {id} is not settled yet: restart Bosco, or see the \
                     pending changes in Personas, before you use this id again"
                ),
            ));
        }
        let file = self.file(&persona);
        if self.core.live.current().persona(id).is_some()
            || std::fs::symlink_metadata(&file).is_ok()
        {
            return Err(EditError::Exists);
        }
        // Counted as the next start counts, the personas Bosco comes with included even when they
        // are not added: accepted here and refused there, one too many kept Bosco from starting.
        let room = crate::personas::MAX_PERSONAS - crate::personas::CONVERSATIONAL.len();
        let own = crate::personas::own_personas(&self.core.dirs.personas_dir)
            .map_err(|e| EditError::Io(e.to_string()))?;
        if own >= room {
            return Err(EditError::invalid(
                "persona",
                format!(
                    "Bosco runs at most {room} personas of your own beside the {} it comes with",
                    crate::personas::CONVERSATIONAL.len()
                ),
            ));
        }
        Ok((persona, file))
    }

    /// What creating persona `id` with `edit` would write, checked as an edit is; nothing is
    /// written. `edit.revision` must be [`NEW`].
    fn prepare_new(
        &self,
        id: &str,
        edit: &DefinitionEdit,
        offers: &BTreeMap<String, Vec<String>>,
    ) -> Result<(Persona, Prepared), EditError> {
        if edit.revision != NEW {
            return Err(EditError::invalid(
                "revision",
                format!("a new persona's revision is {NEW:?}"),
            ));
        }
        let (persona, file) = self.new_persona(id)?;
        let blank = parse_definition(&persona, &file, BLANK).map_err(field_error)?;
        let prepared = self.prepare_from(
            &persona,
            file,
            blank,
            &std::collections::BTreeSet::new(),
            edit,
            offers,
        )?;
        Ok((persona, prepared))
    }

    /// Checks `edit` as [`Self::save`] (for `persona`) or [`Self::create`] (`new` id) would,
    /// writing nothing: what a draft is shown with before the owner saves it.
    pub(crate) async fn check(
        &self,
        persona: &str,
        edit: &DefinitionEdit,
    ) -> Result<(), EditError> {
        let offers = self.offers().await;
        match self.core.live.current().persona(persona) {
            Some(existing) if edit.revision != NEW => {
                self.prepare(existing, edit, &offers).map(drop)
            }
            Some(_) => Err(EditError::Exists),
            None => self.prepare_new(persona, edit, &offers).map(drop),
        }
    }

    /// What a change of `persona`'s MCP grants would write, checked as [`Self::save`] checks an
    /// edit, for a caller that holds [`HostCore::edits`] over several writes. `offers` judges the
    /// newly granted tools. Nothing is written until [`Self::write_held`].
    pub(crate) fn stage_held(
        &self,
        _held: &tokio::sync::MutexGuard<'_, ()>,
        persona: &Persona,
        offers: &BTreeMap<String, Vec<String>>,
        change: impl FnOnce(&mut DefinitionEdit),
    ) -> Result<Staged, EditError> {
        let (text, revision) = self.read(persona)?;
        let file = self.file(persona);
        let definition = parse_definition(persona, &file, &text).map_err(EditError::OnDisk)?;
        let mut edit = self
            .render_view(persona, file, revision, &definition, offers, None)
            .as_edit();
        change(&mut edit);
        let prepared = self.prepare(persona, &edit, offers)?;
        Ok(Staged {
            file: prepared.file,
            before: text,
            after: prepared.rendered,
            roster: prepared.roster,
        })
    }

    /// Writes a staged change and puts its definition in the roster; the services take it up at
    /// the caller's [`HostCore::put_all_in_service`].
    pub(crate) fn write_held(
        &self,
        _held: &tokio::sync::MutexGuard<'_, ()>,
        staged: Staged,
    ) -> Result<(), EditError> {
        write_atomically(&staged.file, staged.after.as_bytes())
            .map_err(|e| EditError::Io(e.to_string()))?;
        self.core.live.set(Arc::new(staged.roster));
        Ok(())
    }

    /// Puts `persona`'s file, as it is now, in the roster: after a change was taken back.
    pub(crate) fn reread_held(&self, _held: &tokio::sync::MutexGuard<'_, ()>, persona: &Persona) {
        match self.on_disk(persona) {
            Ok(definition) => {
                let mut roster = (*self.core.live.current()).clone();
                roster.replace(persona, definition);
                self.core.live.set(Arc::new(roster));
            }
            Err(error) => {
                tracing::warn!(persona = persona.id(), %error, "not read again");
            }
        }
    }

    /// Writes a new persona `id` from `edit` (revision [`NEW`]), checked as an edit is, once:
    /// never over a file that exists, even one that appeared meanwhile. It runs at once, with its
    /// own service, conversations and memory; a persona that cannot be started is not kept.
    ///
    /// # Errors
    /// An invalid edit, an id that is taken ([`EditError::Exists`]), or a failed write.
    pub async fn create(&self, id: &str, edit: DefinitionEdit) -> Result<Created, EditError> {
        let offers = self.offers().await;
        let _edits = self.core.edits.lock().await;
        let (persona, prepared) = self.prepare_new(id, &edit, &offers)?;
        write_staged(&prepared.file, prepared.rendered.as_bytes(), true, || true).map_err(|e| {
            match e.kind() {
                std::io::ErrorKind::AlreadyExists => EditError::Exists,
                _ => EditError::Io(e.to_string()),
            }
        })?;
        if let Err(error) = self.core.add_persona(Arc::new(prepared.roster), &persona) {
            if let Err(error) = std::fs::remove_file(&prepared.file) {
                tracing::warn!(persona = id, %error, "the definition that does not start stays");
            }
            return Err(EditError::Io(error.to_string()));
        }
        // Its granted servers are connected by its service's start.
        Ok(Created {
            persona: persona.id().to_owned(),
            file: prepared.file,
            revision: digest(prepared.rendered.as_bytes()),
            created: true,
        })
    }

    fn file(&self, persona: &Persona) -> PathBuf {
        definition_file(&self.core.dirs.personas_dir, persona)
    }

    /// The file's text and revision.
    fn read(&self, persona: &Persona) -> Result<(String, String), EditError> {
        let file = self.file(persona);
        let limit = withnav_harness::agent::definitions::MAX_FILE_BYTES;
        let bytes = std::fs::read(&file).map_err(|e| EditError::Io(e.to_string()))?;
        if bytes.len() > limit {
            return Err(EditError::OnDisk(definition_error(
                &file,
                "the file is too large",
            )));
        }
        let revision = digest(&bytes);
        let text = String::from_utf8(bytes)
            .map_err(|e| EditError::OnDisk(definition_error(&file, format!("not UTF-8: {e}"))))?;
        Ok((text, revision))
    }

    /// The file's new text: `before`'s header with the edit applied, every setting the editor
    /// does not show kept (a tool set to `false`, a written `mode`), then the role.
    fn render_edit(
        &self,
        persona: &Persona,
        before: &Definition,
        header_keys: &std::collections::BTreeSet<String>,
        edit: &DefinitionEdit,
        offers: &BTreeMap<String, Vec<String>>,
    ) -> Result<String, EditError> {
        let description = edit.description.trim();
        if description.contains(['\n', '\r']) {
            return Err(EditError::invalid("description", "one line only"));
        }
        let role = edit.role.trim();
        if role.is_empty() {
            return Err(EditError::invalid(
                "role",
                "the role, the persona's contract, is empty",
            ));
        }
        let access = match edit.access.as_str() {
            "full" => AgentAccess::Full,
            "read-only" => AgentAccess::ReadOnly,
            other => {
                return Err(EditError::invalid(
                    "access",
                    format!("full or read-only, not {other:?}"),
                ));
            }
        };
        let model = match edit.model.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(model) => {
                // A persona drafted or created here has no running root yet: its prospective one
                // (the edit's, else the default) is only read, never created.
                let workspace = self.core.root(persona).unwrap_or_else(|| {
                    edit.root
                        .clone()
                        .unwrap_or_else(|| self.core.dirs.persona_roots.join(persona.id()))
                });
                self.check_model(&workspace, model)
                    .map_err(|why| EditError::invalid("model", why))?;
                Some(model)
            }
        };
        let (tools, groups) = edit_tools(persona, &before.agent.tools, &edit.tools)?;
        let declared = crate::persona_mcp::declared_servers(&self.core.dirs.config_dir)
            .map_err(|e| EditError::invalid("mcp", e.to_string()))?;
        let (mcp, mcp_servers) = edit_mcp(before, &edit.mcp, &declared, offers)?;
        crate::persona_mcp::scope(&self.core.dirs.config_dir, &mcp, &mcp_servers)
            .map_err(|e| EditError::invalid("mcp", e.to_string()))?;
        let agents = edit.agents.as_ref().unwrap_or(&before.agents);
        if agents.iter().any(|id| !before.agents.contains(id)) {
            // A newly ticked agent must be declared; one since removed stays as written.
            let (_, declared) = crate::acp_agents::Agents::read(&self.core.dirs.config_dir)
                .map_err(|why| EditError::invalid("agents", why))?;
            if let Some(unknown) = agents.iter().find(|id| {
                !before.agents.contains(id) && !declared.agents.iter().any(|a| &a.id == *id)
            }) {
                return Err(EditError::invalid(
                    "agents",
                    format!("no declared agent has the id {unknown:?}"),
                ));
            }
        }
        let auto_tasks = edit.auto_tasks.unwrap_or(before.auto_tasks);
        let auto_tasks_concurrent = edit_auto_task_limit(
            "auto_tasks_concurrent",
            edit.auto_tasks_concurrent,
            before.auto_tasks_concurrent,
        )?;
        let auto_tasks_per_hour = edit_auto_task_limit(
            "auto_tasks_per_hour",
            edit.auto_tasks_per_hour,
            before.auto_tasks_per_hour,
        )?;
        let name = match &edit.name {
            None => before.name.as_deref(),
            Some(name) => name.as_deref().map(str::trim).filter(|n| !n.is_empty()),
        };
        if let Some(why) = name.and_then(crate::personas::invalid_name) {
            return Err(EditError::invalid("name", why));
        }
        let mut header = String::new();
        let line = |header: &mut String, key: &str, value: &str| {
            header.push_str(&format!("{key}: {}\n", quoted(value)));
        };
        if let Some(name) = name {
            line(&mut header, "name", name);
        }
        line(&mut header, "description", description);
        if header_keys.contains("mode") {
            header.push_str("mode: primary\n");
        }
        if let Some(model) = model {
            line(&mut header, "model", model);
        }
        if header_keys.contains("access") || access == AgentAccess::ReadOnly {
            let access = match access {
                AgentAccess::Full => "full",
                AgentAccess::ReadOnly => "read-only",
            };
            header.push_str(&format!("access: {access}\n"));
        }
        if !tools.is_empty() {
            header.push_str("tools:\n");
            for (name, granted) in &tools {
                header.push_str(&format!("  {}: {granted}\n", quoted(name)));
            }
        }
        if !groups.is_empty() {
            header.push_str("groups:\n");
            for group in &groups {
                header.push_str(&format!("  - {}\n", quoted(group)));
            }
        }
        if !mcp.is_empty() {
            header.push_str("mcp:\n");
            for grant in &mcp {
                header.push_str(&format!(
                    "  - server: {}\n    tool: {}\n",
                    quoted(&grant.server),
                    quoted(&grant.tool)
                ));
            }
        }
        if !mcp_servers.is_empty() {
            header.push_str("mcp_servers:\n");
            for server in &mcp_servers {
                header.push_str(&format!("  - {}\n", quoted(server)));
            }
        }
        if !agents.is_empty() {
            header.push_str("agents:\n");
            for id in agents {
                header.push_str(&format!("  - {}\n", quoted(id)));
            }
        }
        if let Some(root) = &edit.root {
            let Some(root) = root.to_str() else {
                return Err(EditError::invalid("root", "the path is not UTF-8"));
            };
            line(&mut header, "root", root);
        }
        // Off is written where it is not the default, or the next reading would turn it on again.
        match edit.memory.unwrap_or(before.memory) {
            true => header.push_str("memory: true\n"),
            false if crate::personas::memory_by_default(persona) => {
                header.push_str("memory: false\n");
            }
            false => {}
        }
        if edit.only_model.unwrap_or(before.only_model) {
            header.push_str("only_model: true\n");
        }
        if auto_tasks {
            header.push_str("auto_tasks: true\n");
        }
        if let Some(limit) = auto_tasks_concurrent {
            header.push_str(&format!("auto_tasks_concurrent: {limit}\n"));
        }
        if let Some(limit) = auto_tasks_per_hour {
            header.push_str(&format!("auto_tasks_per_hour: {limit}\n"));
        }
        let text = format!("---\n{header}---\n{role}\n");
        if text.len() > withnav_harness::agent::definitions::MAX_FILE_BYTES {
            return Err(EditError::invalid(
                "role",
                "the definition would be too large",
            ));
        }
        Ok(text)
    }

    /// Why `model` cannot be a definition's model: it must name a chat model of the catalogue
    /// the persona's conversations read.
    fn check_model(&self, workspace: &Path, model: &str) -> Result<(), String> {
        use withnav_harness::settings::{AssignmentVariant, ModelAssignment};
        let config = &self.core.dirs.config_dir;
        let models = self.core.dirs.models_path();
        let (catalog, _) =
            withnav_harness::provider::config::load_models(Some(&models), workspace, config)
                .map_err(|e| format!("the model catalogue cannot be read: {e}"))?;
        let settings = withnav_harness::settings::load(config).map_err(|e| e.to_string())?;
        withnav_harness::provider::assignments::AssignmentResolver::new(&catalog, &settings)
            .strict_assignment(
                &ModelAssignment {
                    model: model.to_owned(),
                    variant: AssignmentVariant::Default,
                },
                withnav_harness::provider::config::ApiKind::Chat,
                &[],
            )
    }

    fn render_view(
        &self,
        persona: &Persona,
        file: PathBuf,
        revision: String,
        definition: &Definition,
        offers: &BTreeMap<String, Vec<String>>,
        applied: Option<Applied>,
    ) -> DefinitionView {
        let pending_restart = self.pending_restart(persona, definition);
        DefinitionView {
            persona: persona.id().to_owned(),
            name: definition.name.clone(),
            file,
            revision,
            description: definition.agent.description.clone(),
            role: definition.contract.clone(),
            role_note: ROLE_NOTE,
            model: self.model_view(persona, definition),
            access: match definition.agent.access {
                AgentAccess::Full => "full",
                AgentAccess::ReadOnly => "read-only",
            },
            root: RootView {
                configured: definition.root.clone(),
                default: self.core.dirs.persona_roots.join(persona.id()),
                running: self
                    .core
                    .root(persona)
                    .unwrap_or_else(|| self.core.dirs.persona_roots.join(persona.id())),
            },
            tools: group_views(persona, definition),
            mcp: self.mcp_view(persona, definition, offers),
            pending_restart,
            memory: definition.memory,
            agents: definition.agents.clone(),
            declared_agents: if persona.is_coordinator() {
                crate::acp_agents::Agents::read(&self.core.dirs.config_dir)
                    .map(|(_, declared)| declared.agents)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|agent| AgentChoice {
                        id: agent.id,
                        name: agent.name,
                        enabled: agent.enabled,
                    })
                    .collect()
            } else {
                Vec::new()
            },
            auto_tasks: definition.auto_tasks,
            auto_tasks_concurrent: definition.auto_tasks_concurrent,
            auto_tasks_per_hour: definition.auto_tasks_per_hour,
            auto_tasks_note: AUTO_TASKS_NOTE,
            decision_model: crate::persona_readers::decision_model(&self.core),
            applied,
            only_model: definition.only_model,
            readers: crate::persona_readers::readers(&self.core, persona, definition),
            not_in_service: Vec::new(),
        }
    }

    /// The fields of `definition` (the file) the running host does not apply: a hand edit of
    /// the file, read at the next save or start.
    pub(crate) fn pending_restart(
        &self,
        persona: &Persona,
        definition: &Definition,
    ) -> Vec<&'static str> {
        let live = self.core.live.current();
        FIELDS
            .into_iter()
            .filter(|field| {
                live.definition(persona)
                    .is_some_and(|l| differs(field, l, definition))
            })
            .collect()
    }

    /// `persona`'s definition as its file holds it now, without its view.
    pub(crate) fn on_disk(&self, persona: &Persona) -> Result<Definition, EditError> {
        let (text, _) = self.read(persona)?;
        parse_definition(persona, &self.file(persona), &text).map_err(EditError::OnDisk)
    }

    pub(crate) fn model_view(&self, persona: &Persona, definition: &Definition) -> ModelView {
        self.core.model_view(persona, definition)
    }

    fn mcp_view(
        &self,
        persona: &Persona,
        definition: &Definition,
        offers: &BTreeMap<String, Vec<String>>,
    ) -> McpView {
        let (declared, error) =
            match crate::persona_mcp::declared_servers(&self.core.dirs.config_dir) {
                Ok(declared) => (declared, None),
                Err(error) => (Vec::new(), Some(error.to_string())),
            };
        let status = self
            .core
            .service(persona)
            .map(|service| service.mcp_status());
        let mut servers: BTreeMap<String, ServerView> = BTreeMap::new();
        let ids = definition
            .mcp
            .iter()
            .map(|grant| grant.server.as_str())
            .chain(definition.mcp_servers.iter().map(String::as_str))
            .chain(declared.iter().map(String::as_str));
        for id in ids {
            servers.entry(id.to_owned()).or_insert_with(|| ServerView {
                id: id.to_owned(),
                declared: declared.iter().any(|d| d == id),
                state: status.as_ref().and_then(|status| {
                    status
                        .servers
                        .iter()
                        .find(|s| s.server_id == id)
                        .map(|s| s.state.clone())
                }),
                granted: Vec::new(),
                whole: definition.mcp_servers.iter().any(|s| s == id),
                offered: offers.get(id).cloned(),
            });
        }
        for grant in &definition.mcp {
            if let Some(server) = servers.get_mut(&grant.server) {
                server.granted.push(grant.tool.clone());
            }
        }
        McpView {
            servers: servers.into_values().collect(),
            error,
        }
    }
}

/// Each group as `definition` grants it to `persona`.
fn group_views(persona: &Persona, definition: &Definition) -> Vec<GroupView> {
    TOOL_GROUPS
        .iter()
        .map(|group| {
            let whole_allowed =
                group.whole && (!group.coordinator_only || persona.is_coordinator());
            GroupView {
                id: group.id,
                whole: definition.groups.iter().any(|g| g == group.id),
                whole_allowed,
                tools: group
                    .tools()
                    .into_iter()
                    .map(|name| {
                        let reason = refusal(persona, &name);
                        ToolView {
                            granted: definition.tools.contains(&name),
                            available: reason.is_none(),
                            reason,
                            name,
                        }
                    })
                    .collect(),
                note: match group.id {
                    "web" => Some(WEB_NOTE),
                    "shell" => Some(SHELL_NOTE),
                    "delegation" => Some(DELEGATION_NOTE),
                    "missions" => Some(MISSIONS_NOTE),
                    "workflow_notes" => Some(WORKFLOW_NOTES_NOTE),
                    "memory" => Some(MEMORY_NOTE),
                    _ => None,
                },
            }
        })
        .collect()
}

/// The `tools` map and whole groups an edit makes of `before`'s map. A selection sets its
/// tools `true` and drops the `true` of its other members; a tool set to `false` stays so
/// unless the edit grants it. A whole group's members leave the map, the group stands for them.
fn edit_tools(
    persona: &Persona,
    before: &BTreeMap<String, bool>,
    edit: &[GroupEdit],
) -> Result<(BTreeMap<String, bool>, Vec<String>), EditError> {
    let mut tools = before.clone();
    let mut groups = Vec::new();
    for group in &TOOL_GROUPS {
        let field = format!("tools/{}", group.id);
        let mut named = edit.iter().filter(|g| g.group == group.id);
        let (Some(choice), None) = (named.next(), named.next()) else {
            return Err(EditError::invalid(
                &field,
                "every group is given exactly once",
            ));
        };
        let members = group.tools();
        if choice.whole {
            if !group.whole {
                return Err(EditError::invalid(
                    &field,
                    format!(
                        "{} cannot be granted whole; grant its tools by name",
                        group.id
                    ),
                ));
            }
            if group.coordinator_only && !persona.is_coordinator() {
                return Err(EditError::invalid(
                    &field,
                    format!(
                        "{} holds engine tools, granted to the Coordinator only",
                        group.id
                    ),
                ));
            }
            tools.retain(|name, _| !members.contains(name));
            groups.push(group.id.to_owned());
            continue;
        }
        for name in &choice.granted {
            if !members.contains(name) {
                return Err(EditError::invalid(
                    &field,
                    format!("{name:?} is not a tool of {}", group.id),
                ));
            }
            if let Some(why) = refusal(persona, name) {
                return Err(EditError::invalid(&field, why));
            }
        }
        for name in &members {
            if choice.granted.contains(name) {
                tools.insert(name.clone(), true);
            } else if tools.get(name) == Some(&true) {
                tools.remove(name);
            }
        }
    }
    if let Some(other) = edit.iter().find(|g| ToolGroup::named(&g.group).is_none()) {
        return Err(EditError::invalid(
            "tools",
            format!(
                "unknown group {:?}; the groups are {}",
                other.group,
                TOOL_GROUPS.map(|g| g.id).join(", ")
            ),
        ));
    }
    Ok((tools, groups))
}

/// The MCP grants of an edit: the exact pairs and the servers granted whole. A server keeps
/// its mode unless the edit names one. A server the definition did not grant before must be
/// declared in `persona-mcp.json`, and switching a server to whole too: neither may reach a
/// server the owner has not set up. A tool newly granted by name must be one the server
/// offers when its offer is known; a name already granted stays, even while the server is
/// offline or no longer offers it.
fn edit_mcp(
    before: &Definition,
    edit: &[ServerEdit],
    declared: &[String],
    offers: &BTreeMap<String, Vec<String>>,
) -> Result<(Vec<McpGrant>, Vec<String>), EditError> {
    let mut grants: Vec<McpGrant> = Vec::new();
    let mut whole: Vec<String> = Vec::new();
    for (at, server) in edit.iter().enumerate() {
        let id = &server.server;
        let field = format!("mcp/{id}");
        if let Some(why) = crate::personas::invalid_server(id) {
            return Err(EditError::invalid("mcp", why));
        }
        if edit[..at].iter().any(|other| &other.server == id) {
            return Err(EditError::invalid(&field, format!("{id} is given twice")));
        }
        let was_whole = before.mcp_servers.contains(id);
        let was_granted = was_whole || before.mcp.iter().any(|g| &g.server == id);
        let is_declared = declared.contains(id);
        let wants_whole = server.whole.unwrap_or(was_whole);
        if wants_whole {
            if !was_whole && !is_declared {
                return Err(EditError::invalid(
                    &field,
                    format!("{id} is not declared in persona-mcp.json; it cannot be granted whole"),
                ));
            }
            whole.push(id.clone());
            continue;
        }
        if !was_granted && !server.tools.is_empty() && !is_declared {
            return Err(EditError::invalid(
                &field,
                format!("{id} is not declared in persona-mcp.json"),
            ));
        }
        for tool in &server.tools {
            let grant = McpGrant {
                server: id.clone(),
                tool: tool.clone(),
            };
            if let Some(why) = grant.invalid() {
                return Err(EditError::invalid(&field, why));
            }
            if grants.iter().any(|g| g.wire() == grant.wire()) {
                return Err(EditError::invalid(
                    &field,
                    format!("{} is granted twice", grant.wire()),
                ));
            }
            let kept = before.mcp.contains(&grant);
            if !kept
                && let Some(offered) = offers.get(id)
                && !offered.contains(tool)
            {
                return Err(EditError::invalid(
                    &field,
                    format!("{id} does not offer {tool:?}"),
                ));
            }
            grants.push(grant);
        }
    }
    Ok((grants, whole))
}

/// The automatic-task limit an edit writes: absent keeps `before`; `null` inherits the shared
/// default; a signed integer must fall from 1 to [`crate::dirs::AUTO_TASK_BOUND_MAX`] before
/// conversion to `usize`.
fn edit_auto_task_limit(
    field: &str,
    edit: Option<Option<i64>>,
    before: Option<usize>,
) -> Result<Option<usize>, EditError> {
    let max = i64::try_from(crate::dirs::AUTO_TASK_BOUND_MAX).unwrap_or(i64::MAX);
    let limit = match edit {
        Some(None) => None,
        Some(Some(value)) => {
            let invalid = || {
                EditError::invalid(
                    field,
                    format!(
                        "{field} must be an integer from 1 to {}",
                        crate::dirs::AUTO_TASK_BOUND_MAX
                    ),
                )
            };
            if !(1..=max).contains(&value) {
                return Err(invalid());
            }
            Some(usize::try_from(value).map_err(|_| invalid())?)
        }
        None => before,
    };
    Ok(limit)
}

/// Refuses a written definition that does not read back as the edit asked: the file would say
/// something else than what the owner saw.
fn faithful(after: &Definition, edit: &DefinitionEdit) -> Result<(), EditError> {
    if after.contract != edit.role.trim() {
        return Err(EditError::invalid(
            "role",
            "the role cannot be written as given; check its first and last lines",
        ));
    }
    if after.agent.description != edit.description.trim() {
        return Err(EditError::invalid(
            "description",
            "the description cannot be written as given",
        ));
    }
    Ok(())
}

/// Whether `field` differs between two definitions.
fn differs(field: &str, a: &Definition, b: &Definition) -> bool {
    match field {
        "name" => a.name != b.name,
        "description" => a.agent.description != b.agent.description,
        "role" => a.contract != b.contract,
        "model" => a.agent.model != b.agent.model,
        "access" => a.agent.access != b.agent.access,
        "tools" => a.tools != b.tools || a.groups != b.groups || a.agent.tools != b.agent.tools,
        "mcp" => a.mcp != b.mcp || a.mcp_servers != b.mcp_servers,
        "agents" => a.agents != b.agents,
        "root" => a.root != b.root,
        "memory" => a.memory != b.memory,
        "only_model" => a.only_model != b.only_model,
        "auto_tasks" => a.auto_tasks != b.auto_tasks,
        "auto_tasks_concurrent" => a.auto_tasks_concurrent != b.auto_tasks_concurrent,
        "auto_tasks_per_hour" => a.auto_tasks_per_hour != b.auto_tasks_per_hour,
        _ => false,
    }
}

/// A parse or root refusal of the edited definition, as the field of the edit it concerns.
fn field_error(error: DefinitionError) -> EditError {
    let field = match error.field.as_deref() {
        Some("body") => "role",
        Some("groups") => "tools",
        Some("persona_roots") => "root",
        Some(field) => field,
        None => "definition",
    };
    EditError::invalid(field, error.reason)
}

fn definition_error(file: &Path, reason: impl Into<String>) -> DefinitionError {
    DefinitionError {
        file: file.to_path_buf(),
        field: None,
        reason: reason.into(),
    }
}

/// `value` as a YAML double-quoted scalar: a JSON string is one.
fn quoted(value: &str) -> String {
    serde_json::to_string(value).expect("a string serializes")
}

/// The revision of a file's bytes.
pub(crate) fn digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

/// Replaces `file` with `bytes` through a private sibling renamed over it: a reader sees the
/// old file or the new one, never a part, and a failure leaves the old one.
pub(crate) fn write_atomically(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_staged(file, bytes, false, || true).map(drop)
}

/// Replaces `file` with `bytes` as [`write_atomically`] does, only if it still holds `expected`
/// (`None`: does not exist); `false`, with nothing changed, if it does not. A file that appeared is
/// never replaced. One edited by a program that takes no lock is compared once the new content is
/// on disk, so what remains is the instant between that comparison and the rename.
pub(crate) fn replace_unchanged(
    file: &Path,
    expected: Option<&[u8]>,
    bytes: &[u8],
) -> std::io::Result<bool> {
    let Some(expected) = expected else {
        return match write_staged(file, bytes, true, || true) {
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            written => written,
        };
    };
    write_staged(file, bytes, false, || {
        std::fs::symlink_metadata(file).is_ok_and(|found| found.is_file())
            && std::fs::read(file).is_ok_and(|now| now == expected)
    })
}

/// Writes `bytes` as `file` through a private sibling: renamed over it, or, with `new`, linked
/// in place so a file that exists is never replaced (`AlreadyExists`). `still` is asked once the
/// sibling is on disk, just before it takes the name; `false` gives the write up.
fn write_staged(
    file: &Path,
    bytes: &[u8],
    new: bool,
    still: impl FnOnce() -> bool,
) -> std::io::Result<bool> {
    use std::io::Write;
    let dir = file
        .parent()
        .ok_or_else(|| std::io::Error::other("the definition file has no folder"))?;
    let name = file
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| std::io::Error::other("the definition file has no name"))?;
    let staged = dir.join(format!(".{name}.{}.new", ulid::Ulid::generate()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let result = (|| {
        let mut out = options.open(&staged)?;
        out.write_all(bytes)?;
        out.sync_all()?;
        if !still() {
            return Ok(false);
        }
        if new {
            std::fs::hard_link(&staged, file)?;
            std::fs::remove_file(&staged)?;
        } else {
            std::fs::rename(&staged, file)?;
        }
        #[cfg(unix)]
        std::fs::File::open(dir)?.sync_all()?;
        Ok(true)
    })();
    if !matches!(result, Ok(true)) {
        let _ = std::fs::remove_file(&staged);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given a file edited, removed, created or turned into a link since it was read
    // When it is replaced on what was read
    // Then nothing is changed or left beside it; the same content is replaced, a missing file created
    #[test]
    fn a_file_changed_since_it_was_read_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f.json");
        let names = || {
            let mut names: Vec<_> = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            names.sort();
            names
        };
        assert!(!replace_unchanged(&file, Some(b"read"), b"new").unwrap());
        assert!(names().is_empty());
        assert!(replace_unchanged(&file, None, b"read").unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), b"read");
        std::fs::write(&file, "by hand").unwrap();
        for expected in [None, Some(&b"read"[..])] {
            assert!(!replace_unchanged(&file, expected, b"new").unwrap());
            assert_eq!(std::fs::read(&file).unwrap(), b"by hand");
        }
        assert!(replace_unchanged(&file, Some(b"by hand"), b"new").unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
        assert_eq!(names(), ["f.json"]);
        #[cfg(unix)]
        {
            let target = dir.path().join("target");
            std::fs::rename(&file, &target).unwrap();
            std::os::unix::fs::symlink(&target, &file).unwrap();
            assert!(!replace_unchanged(&file, Some(b"new"), b"newer").unwrap());
            assert!(file.symlink_metadata().unwrap().is_symlink());
            assert_eq!(names(), ["f.json", "target"]);
        }
    }
}
