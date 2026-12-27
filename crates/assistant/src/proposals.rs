//! What the Coordinator prepared for the owner: kept by the engine, shown and answered here. What
//! he reads is fixed when it is prepared, his answer names the version he was shown, and the thing
//! exists only once he accepts.

pub(crate) mod app;
pub(crate) mod definition;
pub(crate) mod mcp_server;
pub(crate) mod outside_agent;
pub(crate) mod persona;
pub(crate) mod scheduled_task;
pub(crate) mod setting;

use std::sync::Arc;

use assistant_api::extension::ShownExtension;
use assistant_api::web::{DefinitionChange, ProposalItem};
use assistant_engine::EngineError;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use withnav_harness::tools::ToolResult;

use crate::administration::Administration;
use crate::persona_editor::digest;
use crate::persona_host::HostCore;
use crate::personas::Persona;

#[derive(Serialize, Deserialize)]
pub(crate) struct Line {
    label: String,
    value: String,
}

impl Line {
    fn new(label: &str, value: String) -> Self {
        Self {
            label: label.to_owned(),
            value,
        }
    }
}

/// A long text, in markdown.
#[derive(Serialize, Deserialize)]
pub(crate) struct Text {
    title: String,
    markdown: String,
}

/// An answer that accepts, and its button.
#[derive(Serialize, Deserialize)]
pub(crate) struct Choice {
    id: String,
    label: String,
}

impl Choice {
    fn new(id: &str, label: &str) -> Self {
        Self {
            id: id.to_owned(),
            label: label.to_owned(),
        }
    }
}

/// What the owner reads of a proposal.
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Sheet {
    lines: Vec<Line>,
    text: Option<Text>,
    warnings: Vec<String>,
    choices: Vec<Choice>,
    /// Where the thing is once accepted.
    link: Option<String>,
    /// What he may correct before he accepts; his correction comes back with his answer.
    edit: Option<Value>,
    /// The workflow or source version accepting activates.
    #[serde(skip_serializing_if = "Option::is_none")]
    definition: Option<DefinitionChange>,
    /// The app version accepting puts in service, or the app it takes away.
    #[serde(skip_serializing_if = "Option::is_none")]
    app: Option<Box<ShownExtension>>,
}

impl Sheet {
    fn accepted_by(label: &str) -> Self {
        Self {
            choices: vec![Choice::new("accept", label)],
            ..Self::default()
        }
    }
}

/// What accepting a proposal of each kind does; never holds a secret.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Change {
    Persona(persona::Change),
    ScheduledTask(scheduled_task::Change),
    Setting(setting::Change),
    OutsideAgent(outside_agent::Change),
    McpServer(mcp_server::Change),
    /// The id of the engine's own proposal of a workflow or a source.
    #[serde(skip)]
    Definition(String),
    /// The id of the engine's own proposal of an app.
    #[serde(skip)]
    App(String),
}

impl Change {
    /// Adds to `sheet` what depends on how things are now, and says why it can no longer be
    /// accepted as it is.
    async fn show(&self, host: &Arc<HostCore>, sheet: &mut Sheet) -> Option<String> {
        match self {
            Self::Persona(change) => change.blocked(host).await,
            Self::ScheduledTask(change) => change.blocked(host),
            Self::Setting(change) => change.blocked(host),
            Self::OutsideAgent(change) => change.blocked(&host.dirs.config_dir),
            // Nothing blocks it: what it replaces is told, and chosen.
            Self::McpServer(change) => {
                change.complete(host, sheet);
                None
            }
            Self::Definition(id) => definition::show(host, id, sheet),
            Self::App(id) => app::show(host, id, sheet).await,
        }
    }

    /// Lets go of what it stored: it will never be accepted.
    fn discard(&self, host: &HostCore) {
        match self {
            Self::McpServer(change) => change.discard(host),
            Self::Persona(_)
            | Self::ScheduledTask(_)
            | Self::Setting(_)
            | Self::OutsideAgent(_)
            | Self::Definition(_)
            | Self::App(_) => {}
        }
    }

    /// Takes over what it may keep of `former`, which it replaces, and discards the rest; the
    /// sheet, when that changes it.
    fn succeed(&mut self, host: &HostCore, former: Change) -> Option<Sheet> {
        match (self, former) {
            (Self::McpServer(change), Self::McpServer(former)) => change.succeed(host, former),
            (_, former) => {
                former.discard(host);
                None
            }
        }
    }

    async fn apply(
        self,
        host: &Arc<HostCore>,
        admin: &Administration,
        id: &str,
        sheet: &Sheet,
        choice: &str,
        edited: Option<Value>,
    ) -> Result<(), String> {
        match self {
            Self::Persona(change) => change.apply(host).await,
            Self::ScheduledTask(change) => change.apply(host, id, edited).await,
            Self::Setting(change) => change.apply(host, admin).await,
            Self::OutsideAgent(change) => change.apply(admin, choice == "replace", edited).await,
            Self::McpServer(change) => change.apply(host, admin, edited).await,
            Self::Definition(id) => definition::apply(host, &id, sheet).await,
            Self::App(id) => app::apply(host, &id, sheet, choice).await,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Content {
    sheet: Sheet,
    change: Change,
}

/// A proposal as its kind prepared it.
pub(crate) struct Prepared {
    kind: &'static str,
    /// What accepting creates or changes; none when each acceptance makes a new thing.
    target: Option<String>,
    summary: String,
    content: Content,
    /// The proposal this one corrects, whatever its target.
    replaces: Option<String>,
}

/// Why nothing was proposed: the tool error's code and message.
pub(crate) type Refused = (&'static str, String);

fn unreadable(error: serde_json::Error) -> EngineError {
    EngineError::Store(format!("proposal: {error}"))
}

async fn keep(
    host: &Arc<HostCore>,
    conversation: String,
    mut prepared: Prepared,
) -> Result<String, EngineError> {
    let _one = host.proposals.lock().await;
    let proposal = ProposalItem {
        id: String::new(),
        kind: prepared.kind.to_owned(),
        target: prepared.target,
        state: "open".to_owned(),
        summary: prepared.summary,
        persona: Some(Persona::Coordinator.id().to_owned()),
        conversation: Some(conversation),
        content: serde_json::to_string(&prepared.content).map_err(unreadable)?,
    };
    let (id, former) = host.engine.propose(proposal, prepared.replaces).await?;
    for former in former {
        let former: Content = serde_json::from_str(&former).map_err(unreadable)?;
        if let Some(sheet) = prepared.content.change.succeed(host, former.change) {
            prepared.content.sheet = sheet;
            let content = serde_json::to_string(&prepared.content).map_err(unreadable)?;
            host.engine.rewrite_proposal(&id, content).await?;
        }
    }
    Ok(id)
}

/// Keeps what the Coordinator prepared in `conversation` and tells its model that it waits.
pub(crate) async fn propose(
    host: &Arc<HostCore>,
    conversation: String,
    prepared: Result<Prepared, Refused>,
) -> ToolResult {
    let prepared = match prepared {
        Ok(prepared) => prepared,
        Err((code, message)) => return ToolResult::error(code, message),
    };
    let mut told = json!({
        "summary": prepared.summary,
        "proposed": prepared.content.sheet,
        "saved": false,
        "next": "Nothing is saved. The owner reads this proposal under this message or in Aujourd'hui on Bosco's page (from Telegram, he opens the page) and accepts it; until then nothing changes. Say it is prepared, never that it is done.",
    });
    match keep(host, conversation, prepared).await {
        Ok(id) => {
            told["proposal"] = json!(id);
            ToolResult::ok(told.to_string()).with_metadata(json!({ "proposal": id }))
        }
        Err(error) => ToolResult::error("unavailable", error.to_string()),
    }
}

/// A proposal as the owner sees it now.
#[derive(Serialize)]
pub(crate) struct View {
    #[serde(flatten)]
    item: ProposalItem,
    #[serde(flatten)]
    sheet: Sheet,
    /// Why an open proposal can no longer be accepted as it is.
    blocked: Option<String>,
    /// The digest of all of the above: the version an answer is given on.
    shown: String,
}

pub(crate) async fn read(
    host: &Arc<HostCore>,
    id: &str,
) -> Result<Option<(View, Change)>, EngineError> {
    let Some(item) = host.engine.proposal(id)? else {
        return Ok(None);
    };
    let Content { mut sheet, change } = match item.kind.as_str() {
        "workflow" | "source" => definition::content(&item),
        app::KIND => app::content(host, &item),
        _ => serde_json::from_str(&item.content).map_err(unreadable)?,
    };
    let blocked = if item.state == "open" {
        change.show(host, &mut sheet).await
    } else {
        None
    };
    let mut view = View {
        item,
        sheet,
        blocked,
        shown: String::new(),
    };
    // A try run since he read it is no change of what he accepts.
    let report = view
        .sheet
        .definition
        .as_mut()
        .and_then(|definition| definition.test_report.take());
    view.shown = digest(&serde_json::to_vec(&view).map_err(unreadable)?);
    if let Some(definition) = &mut view.sheet.definition {
        definition.test_report = report;
    }
    Ok(Some((view, change)))
}

/// The owner's answer: the version he was shown, one of its choices or `refuse`, and what he
/// corrected.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reply {
    shown: String,
    choice: String,
    edited: Option<Value>,
}

pub(crate) enum Answered {
    Done,
    Missing,
    /// Settled already, or no longer what the owner was shown.
    Changed,
    /// It cannot be applied, and stays open.
    Invalid(String),
}

/// Applies proposal `id` once, or refuses it, as `reply` says.
pub(crate) async fn answer(
    host: &Arc<HostCore>,
    admin: &Administration,
    id: &str,
    reply: Reply,
) -> Result<Answered, EngineError> {
    let _one = host.proposals.lock().await;
    let Some((view, change)) = read(host, id).await? else {
        return Ok(Answered::Missing);
    };
    if view.item.state != "open" || view.shown != reply.shown {
        return Ok(Answered::Changed);
    }
    let state = if reply.choice == "refuse" {
        change.discard(host);
        "refused"
    } else {
        if !view.sheet.choices.iter().any(|c| c.id == reply.choice) {
            return Ok(Answered::Invalid(format!("no choice {:?}", reply.choice)));
        }
        if let (Some(why), None) = (view.blocked, &reply.edited) {
            return Ok(Answered::Invalid(why));
        }
        let applied = change.apply(host, admin, id, &view.sheet, &reply.choice, reply.edited);
        if let Err(why) = applied.await {
            return Ok(Answered::Invalid(why));
        }
        "accepted"
    };
    host.engine.settle_proposal(id, state).await?;
    Ok(Answered::Done)
}

/// Stores the token the owner typed for proposal `id`, which keeps the secret's name only.
pub(crate) async fn keep_token(
    host: &Arc<HostCore>,
    id: &str,
    value: &str,
) -> Result<Answered, EngineError> {
    let _one = host.proposals.lock().await;
    let Some(item) = host.engine.proposal(id)? else {
        return Ok(Answered::Missing);
    };
    if item.state != "open" {
        return Ok(Answered::Changed);
    }
    let content: Content = serde_json::from_str(&item.content).map_err(unreadable)?;
    let Change::McpServer(mut server) = content.change else {
        return Ok(Answered::Invalid("no token is asked here".to_owned()));
    };
    let sheet = match server.keep_token(host, value) {
        Ok(sheet) => sheet,
        Err(why) => return Ok(Answered::Invalid(why)),
    };
    let content = Content {
        sheet,
        change: Change::McpServer(server),
    };
    let content = serde_json::to_string(&content).map_err(unreadable)?;
    host.engine.rewrite_proposal(id, content).await?;
    Ok(Answered::Done)
}
