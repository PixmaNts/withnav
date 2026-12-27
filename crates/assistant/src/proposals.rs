//! What Bosco prepared for the owner: kept by the engine, shown and answered here. Each kind says
//! what it shows, why it can no longer be accepted, and how it is applied. The thing exists only
//! once the owner accepts, and his answer names the version he was shown.

pub(crate) mod persona;

use std::sync::Arc;

use assistant_api::web::{ProposalItem, ProposalState};
use assistant_engine::{EngineError, NewProposal};
use serde::{Deserialize, Serialize};

use crate::persona_editor::digest;
use crate::persona_host::HostCore;
use crate::personas::Persona;

/// What a proposal of each kind keeps to be shown and applied; never a secret.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Change {
    Persona(persona::Change),
}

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
#[derive(Serialize)]
pub(crate) struct Sheet<'a> {
    lines: &'a [Line],
    text: Option<&'a Text>,
    /// What the accepting button says.
    accept: &'static str,
    /// Where the thing is once accepted.
    link: String,
}

impl Change {
    fn kind(&self) -> &'static str {
        match self {
            Self::Persona(_) => "persona",
        }
    }

    /// What accepting creates or changes.
    fn target(&self) -> Option<String> {
        match self {
            Self::Persona(change) => Some(change.persona.clone()),
        }
    }

    pub(crate) fn summary(&self) -> String {
        match self {
            Self::Persona(change) => change.summary(),
        }
    }

    pub(crate) fn sheet(&self) -> Sheet<'_> {
        match self {
            Self::Persona(change) => change.sheet(),
        }
    }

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

/// Keeps `change`, prepared by `persona` in `conversation`, and returns its id.
pub(crate) async fn put(
    host: &Arc<HostCore>,
    persona: &Persona,
    conversation: String,
    change: &Change,
) -> Result<String, EngineError> {
    let _one = host.proposals.lock().await;
    host.engine
        .propose(NewProposal {
            kind: change.kind().to_owned(),
            target: change.target(),
            persona: Some(persona.id().to_owned()),
            conversation: Some(conversation),
            summary: change.summary(),
            content: serde_json::to_string(change).map_err(unreadable)?,
        })
        .await
}

fn unreadable(error: serde_json::Error) -> EngineError {
    EngineError::Store(format!("proposal: {error}"))
}

/// A proposal as the owner sees it now.
#[derive(Serialize)]
pub(crate) struct View<'a> {
    #[serde(flatten)]
    item: &'a ProposalItem,
    #[serde(flatten)]
    sheet: Sheet<'a>,
    /// Why an open proposal can no longer be accepted.
    blocked: Option<&'a str>,
    /// The digest of all of the above.
    shown: String,
}

/// A proposal read and judged as things are now.
pub(crate) struct Judged {
    item: ProposalItem,
    change: Change,
    blocked: Option<String>,
}

impl Judged {
    pub(crate) fn view(&self) -> Result<View<'_>, EngineError> {
        let mut view = View {
            item: &self.item,
            sheet: self.change.sheet(),
            blocked: self.blocked.as_deref(),
            shown: String::new(),
        };
        view.shown = digest(&serde_json::to_vec(&view).map_err(unreadable)?);
        Ok(view)
    }
}

pub(crate) async fn read(host: &Arc<HostCore>, id: &str) -> Result<Option<Judged>, EngineError> {
    let Some(stored) = host.engine.proposal(id)? else {
        return Ok(None);
    };
    let change: Change = serde_json::from_str(&stored.content).map_err(unreadable)?;
    let blocked = match stored.item.state {
        ProposalState::Open => change.blocked(host).await,
        ProposalState::Accepted | ProposalState::Refused | ProposalState::Replaced => None,
    };
    Ok(Some(Judged {
        item: stored.item,
        change,
        blocked,
    }))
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
    let Some(judged) = read(host, id).await? else {
        return Ok(Answered::Missing);
    };
    if judged.item.state != ProposalState::Open || judged.view()?.shown != shown {
        return Ok(Answered::Changed);
    }
    let state = if accept {
        if let Some(why) = judged.blocked {
            return Ok(Answered::Invalid(why));
        }
        if let Err(why) = judged.change.apply(host).await {
            return Ok(Answered::Invalid(why));
        }
        ProposalState::Accepted
    } else {
        ProposalState::Refused
    };
    host.engine.settle_proposal(id, state).await?;
    Ok(Answered::Done)
}
