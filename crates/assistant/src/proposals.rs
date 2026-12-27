//! What Bosco prepared for the owner: kept by the engine, shown and answered here. What he reads
//! is fixed when it is prepared, his answer names the version he was shown, and the thing exists
//! only once he accepts.

pub(crate) mod persona;

use std::sync::Arc;

use assistant_api::web::ProposalItem;
use assistant_engine::EngineError;
use serde::{Deserialize, Serialize};

use crate::persona_editor::digest;
use crate::persona_host::HostCore;
use crate::personas::Persona;

#[derive(Serialize, Deserialize)]
pub(crate) struct Line {
    label: String,
    value: String,
}

/// A long text, in markdown.
#[derive(Serialize, Deserialize)]
pub(crate) struct Text {
    title: String,
    markdown: String,
}

/// What the owner reads of a proposal.
#[derive(Serialize, Deserialize)]
pub(crate) struct Sheet {
    lines: Vec<Line>,
    text: Option<Text>,
    /// What the accepting button says.
    accept: String,
    /// Where the thing is once accepted.
    link: Option<String>,
}

/// What accepting a proposal of each kind does; never holds a secret.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Change {
    Persona(persona::Change),
}

impl Change {
    /// Why it can no longer be accepted, as things are now.
    async fn blocked(&self, host: &Arc<HostCore>) -> Option<String> {
        match self {
            Self::Persona(change) => change.blocked(host).await,
        }
    }

    async fn apply(self, host: &Arc<HostCore>) -> Result<(), String> {
        match self {
            Self::Persona(change) => change.apply(host).await,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Content {
    pub(crate) sheet: Sheet,
    change: Change,
}

/// A proposal as its kind prepared it.
pub(crate) struct Prepared {
    kind: &'static str,
    /// What accepting creates or changes; none when each acceptance makes a new thing.
    target: Option<String>,
    pub(crate) summary: String,
    pub(crate) content: Content,
    /// The proposal this one corrects, whatever its target.
    replaces: Option<String>,
}

fn unreadable(error: serde_json::Error) -> EngineError {
    EngineError::Store(format!("proposal: {error}"))
}

/// Keeps what `persona` prepared in `conversation`, and returns its id.
pub(crate) async fn put(
    host: &Arc<HostCore>,
    persona: &Persona,
    conversation: String,
    prepared: Prepared,
) -> Result<String, EngineError> {
    let _one = host.proposals.lock().await;
    let proposal = ProposalItem {
        id: String::new(),
        kind: prepared.kind.to_owned(),
        target: prepared.target,
        state: "open".to_owned(),
        summary: prepared.summary,
        persona: Some(persona.id().to_owned()),
        conversation: Some(conversation),
        content: serde_json::to_string(&prepared.content).map_err(unreadable)?,
    };
    host.engine.propose(proposal, prepared.replaces).await
}

/// A proposal as the owner sees it now.
#[derive(Serialize)]
pub(crate) struct View {
    #[serde(flatten)]
    item: ProposalItem,
    #[serde(flatten)]
    sheet: Sheet,
    /// Why an open proposal can no longer be accepted.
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
    let Content { sheet, change } = serde_json::from_str(&item.content).map_err(unreadable)?;
    let blocked = if item.state == "open" {
        change.blocked(host).await
    } else {
        None
    };
    let mut view = View {
        item,
        sheet,
        blocked,
        shown: String::new(),
    };
    view.shown = digest(&serde_json::to_vec(&view).map_err(unreadable)?);
    Ok(Some((view, change)))
}

pub(crate) enum Answered {
    Done,
    Missing,
    /// Settled already, or no longer what the owner was shown.
    Changed,
    /// It cannot be applied, and stays open.
    Invalid(String),
}

/// The owner's answer to the version `shown` of proposal `id`: accepted and applied once, or
/// refused.
pub(crate) async fn answer(
    host: &Arc<HostCore>,
    id: &str,
    shown: &str,
    accept: bool,
) -> Result<Answered, EngineError> {
    let _one = host.proposals.lock().await;
    let Some((view, change)) = read(host, id).await? else {
        return Ok(Answered::Missing);
    };
    if view.item.state != "open" || view.shown != shown {
        return Ok(Answered::Changed);
    }
    let state = if accept {
        if let Some(why) = view.blocked {
            return Ok(Answered::Invalid(why));
        }
        if let Err(why) = change.apply(host).await {
            return Ok(Answered::Invalid(why));
        }
        "accepted"
    } else {
        "refused"
    };
    host.engine.settle_proposal(id, state).await?;
    Ok(Answered::Done)
}
