//! Workflow versions as the owner approves them: a persona proposes a definition, the engine
//! stores it as one numbered version with a card, and the owner's answer to that card activates
//! exactly that version or nothing. A proposal whose id names an existing workflow replaces its
//! active version when approved, based on the version active at proposal time.

use assistant_api::web::{
    CallableWorkflowItem, CardChange, CardItem, CardSubject, Diagnostic, KindRef, SourceItem,
    WithdrawnRight, WorkflowCallable, WorkflowVersionItem,
};
use assistant_core::{definitions, display};
use serde_json::Value;

use super::{Engine, EngineError, fresh_id, workflows};
use crate::cards::{Answer, AnswerOutcome, Answering, REFUSE, Surface};
use crate::store::definitions::{AnswerResult, Answered, ProposalIds, Proposed, RolledBack};
use crate::store::views::{CardRecord, StoredChange};

/// The most bytes a proposed definition may take. The supported subset fits in a few kilobytes;
/// the bound keeps a runaway model output out of the writer.
pub const MAX_DEFINITION_BYTES: usize = 64 * 1024;

/// The codes [`Engine::propose_workflow_rollback`] refuses with before any validation, as the one
/// diagnostic of a `Proposal::Invalid`: nothing was stored. They avoid the validator's own codes
/// (a `call` step to an absent workflow is `unknown_workflow`), so a caller can tell a refused
/// request from a stored definition the catalogue no longer accepts.
/// No workflow has this id.
pub const NOT_FOUND: &str = "not_found";
/// The workflow has no stored version with the requested number.
pub const UNKNOWN_VERSION: &str = "unknown_version";
/// The requested version is the active one, or has exactly its content.
pub const ALREADY_ACTIVE: &str = "already_active";

/// What a proposal did.
#[derive(Clone, Debug, PartialEq)]
pub enum Proposal {
    /// The pending card of the proposed version. `reused` when the same definition already had
    /// a pending card, which is returned unchanged.
    Proposed {
        card: Box<CardItem>,
        version: u64,
        reused: bool,
    },
    /// Refused, nothing stored: one diagnostic per problem, with its path and step id.
    Invalid(Vec<Diagnostic>),
}

/// What the owner's answer to a card did. Every variant but [`CardAnswered::Missing`] and
/// [`CardAnswered::UnknownOption`] carries the card as it is after the answer was processed.
#[derive(Clone, Debug, PartialEq)]
pub enum CardAnswered {
    /// This answer is the card's answer; an approval of a change card activated its version.
    Answered(Box<CardItem>),
    /// The binding is not the card's: the owner saw another version. Nothing recorded.
    Changed(Box<CardItem>),
    /// The card was replaced or withdrawn before this answer.
    Withdrawn(Box<CardItem>),
    /// Already answered (the card says by whom and how), or expired, now included.
    NotPending(Box<CardItem>),
    /// The target gained an active version since the proposal: the card is withdrawn.
    StaleBase(Box<CardItem>),
    /// The stored version no longer validates or no longer matches the card: withdrawn.
    Invalidated(Box<CardItem>),
    /// An approval was refused by the target's installed state (for a source, an installed event
    /// kind with a different payload schema): nothing changed and the card is still pending.
    Rejected(Vec<Diagnostic>),
    UnknownOption,
    Missing,
}

impl Engine {
    /// The MCP tools the agent steps of `definition` list that the host knows to only read.
    fn reading_tools(&self, definition: &str) -> Vec<String> {
        use assistant_core::definitions::{blocks, validator::AGENT_MCP_TOOL_PREFIX};
        let tools = self.tools.read().unwrap_or_else(|e| e.into_inner()).clone();
        let (Some(tools), Ok(definition)) = (tools, serde_json::from_str::<Value>(definition))
        else {
            return Vec::new();
        };
        let persona = definition["persona"].as_str().unwrap_or_default();
        let mut reading: Vec<String> = blocks::all(&definition["steps"])
            .into_iter()
            .filter_map(|step| step["agent"]["tools"].as_array())
            .flatten()
            .filter_map(Value::as_str)
            .filter(|tool| {
                tool.strip_prefix(AGENT_MCP_TOOL_PREFIX)
                    .and_then(|target| target.split_once('/'))
                    .is_some_and(|(server, name)| tools.only_reads(persona, server, name))
            })
            .map(str::to_owned)
            .collect();
        reading.sort();
        reading.dedup();
        reading
    }

    /// Propose `bytes`, the JSON text of a lang 1 workflow definition, as a new workflow or as a
    /// new version of the existing workflow its id names. The bytes go to the strict parser as
    /// they are: duplicate keys and fractional numbers are refused there, never folded by an
    /// earlier decoding.
    pub async fn propose_workflow(&self, bytes: Vec<u8>) -> Result<Proposal, EngineError> {
        self.propose_workflow_on_base(bytes, None).await
    }

    pub(super) async fn propose_workflow_replacement(
        &self,
        bytes: Vec<u8>,
        id: String,
        version: u64,
    ) -> Result<Proposal, EngineError> {
        self.propose_workflow_on_base(bytes, Some((id, version)))
            .await
    }

    async fn propose_workflow_on_base(
        &self,
        bytes: Vec<u8>,
        base: Option<(String, u64)>,
    ) -> Result<Proposal, EngineError> {
        if bytes.len() > MAX_DEFINITION_BYTES {
            return Ok(Proposal::Invalid(vec![Diagnostic {
                code: "too_large".into(),
                path: String::new(),
                step_id: None,
                message: format!("a definition takes at most {MAX_DEFINITION_BYTES} bytes"),
            }]));
        }
        self.install_approved_kinds().await?;
        let now = self.clock.now();
        let ids = ProposalIds {
            change_id: fresh_id("change", now),
            card_id: fresh_id("card", now),
        };
        let proposed = self
            .store
            .propose_workflow(bytes, ids, self.clock.clone(), self.host(), base)
            .await?;
        self.completed(proposal(proposed)?)
    }

    /// Propose `bytes`, the JSON text of a lang 1 source definition: one fixed https fetch, a
    /// cron schedule, an N1 program and the event payload schema. The card names the network
    /// origin right; approval installs the event kind `source.<id>@1` and the source row.
    pub async fn propose_source(&self, bytes: Vec<u8>) -> Result<Proposal, EngineError> {
        if bytes.len() > MAX_DEFINITION_BYTES {
            return Ok(Proposal::Invalid(vec![Diagnostic {
                code: "too_large".into(),
                path: String::new(),
                step_id: None,
                message: format!("a definition takes at most {MAX_DEFINITION_BYTES} bytes"),
            }]));
        }
        self.install_approved_kinds().await?;
        let now = self.clock.now();
        let ids = ProposalIds {
            change_id: fresh_id("change", now),
            card_id: fresh_id("card", now),
        };
        let proposed = self
            .store
            .propose_source(bytes, ids, self.clock.clone(), self.host())
            .await?;
        self.completed(proposal(proposed)?)
    }

    /// The home's approved HTTP input sources, ordered by id.
    pub fn sources(&self) -> Result<Vec<SourceItem>, EngineError> {
        Ok(self.store.http_sources()?)
    }

    /// The owner's notes, the clock and the owner's completion of a task are approved kinds in
    /// every home, before any proposal reads them.
    async fn install_approved_kinds(&self) -> Result<(), EngineError> {
        self.install_owner_note().await?;
        self.install_clock().await?;
        self.install_owner_done().await
    }

    /// Propose version `version` of workflow `id` again, as a new version based on the active
    /// one: the stored canonical definition goes through the same validation, card and approval
    /// as any modification, so the card shows the active version as `base_definition`, the
    /// version proposed again as `definition` and the rights that change. Nothing activates
    /// before the owner approves, and no version is deleted or rewritten.
    ///
    /// Refused as `Proposal::Invalid`, with nothing stored: [`NOT_FOUND`],
    /// [`UNKNOWN_VERSION`], [`ALREADY_ACTIVE`] (the version is the active one or has its exact
    /// content), or the diagnostics of a definition the catalogue no longer accepts (a tool, a
    /// model or a persona the host has dropped since).
    pub async fn propose_workflow_rollback(
        &self,
        id: &str,
        version: u64,
    ) -> Result<Proposal, EngineError> {
        self.install_approved_kinds().await?;
        let now = self.clock.now();
        let ids = ProposalIds {
            change_id: fresh_id("change", now),
            card_id: fresh_id("card", now),
        };
        let refused = |code: &str, path: &str, message: &str| {
            Ok(Proposal::Invalid(vec![Diagnostic {
                code: code.into(),
                path: path.into(),
                step_id: None,
                message: message.into(),
            }]))
        };
        let Ok(stored_version) = i64::try_from(version) else {
            return refused(
                UNKNOWN_VERSION,
                "/version",
                "no such version of this workflow",
            );
        };
        let rolled_back = self
            .store
            .propose_workflow_rollback(
                id.to_owned(),
                stored_version,
                ids,
                self.clock.clone(),
                self.host(),
            )
            .await?;
        match rolled_back {
            RolledBack::UnknownWorkflow => refused(NOT_FOUND, "/id", "no such workflow"),
            RolledBack::UnknownVersion => refused(
                UNKNOWN_VERSION,
                "/version",
                "no such version of this workflow",
            ),
            RolledBack::AlreadyActive => refused(
                ALREADY_ACTIVE,
                "/version",
                "this version is the active one, or has exactly its content",
            ),
            RolledBack::Proposed(proposed) => self.completed(proposal(proposed)?),
        }
    }

    /// Workflow `id`'s stored versions, newest first, as metadata (never the definition): `None`
    /// when no workflow has this id.
    pub fn workflow_versions(
        &self,
        id: &str,
    ) -> Result<Option<Vec<WorkflowVersionItem>>, EngineError> {
        let Some(stored) = self.store.workflow_versions(id.to_owned(), self.now_ms())? else {
            return Ok(None);
        };
        let active = stored.active_version;
        Ok(Some(
            stored
                .rows
                .into_iter()
                .map(|row| WorkflowVersionItem {
                    active: active == Some(row.version),
                    sentence: serde_json::from_str::<Value>(&row.definition)
                        .ok()
                        .filter(|value| value["kind"] == "workflow")
                        .map(|value| workflows::sentence(&value, &subscriptions(&value))),
                    version: row.version,
                    hash: row.hash,
                    base_version: row.base_version,
                    state: row.card_state,
                    card_id: row.card_id,
                    created_at: row.card_created_at,
                })
                .collect(),
        ))
    }

    /// The callable contract of workflow `id`'s active version, as declared and as its execute
    /// grants stand now (an owner revocation narrows `effective`); `None` when the workflow is
    /// unknown, has no active version or its active version declares no callable contract.
    pub fn workflow_callable(&self, id: &str) -> Result<Option<WorkflowCallable>, EngineError> {
        Ok(self.store.workflow_callable(id.to_owned(), self.now_ms())?)
    }

    /// The callable workflows persona `persona` may use now, ordered by id: enabled workflows
    /// whose active version allows it and still holds an unrevoked execute grant for it, each
    /// with whether that persona is pinned (primary) or only searchable (secondary).
    pub fn callable_workflows(
        &self,
        persona: &str,
    ) -> Result<Vec<CallableWorkflowItem>, EngineError> {
        Ok(self
            .store
            .persona_callables(persona.to_owned(), self.now_ms())?)
    }

    fn completed(&self, mut proposal: Proposal) -> Result<Proposal, EngineError> {
        if let Proposal::Proposed { card, .. } = &mut proposal {
            self.complete(std::slice::from_mut(card))?;
        }
        Ok(proposal)
    }

    /// Fill what change cards show of the home as it stands now, stored nowhere: the withdrawn
    /// rights they ask for and the other workflows they affect.
    pub(super) fn complete(&self, cards: &mut [CardItem]) -> Result<(), EngineError> {
        if cards.iter().all(|card| card.change.is_none()) {
            return Ok(());
        }
        // A home that cannot be read this way still shows its cards, which say so.
        let readers = self
            .store
            .readers()
            .inspect_err(|error| tracing::warn!(%error, "reading the workflows a card affects"))
            .ok();
        for card in cards {
            self.name_withdrawn(card)?;
            if let Some(change) = &mut card.change {
                change.affected_readers = readers.as_ref().map(|readers| {
                    readers
                        .iter()
                        .filter(|reader| reader.reads(&change.target_kind, &change.target_id))
                        .map(|reader| reader.id.clone())
                        .collect()
                });
            }
        }
        Ok(())
    }

    /// Fill a pending workflow change card's withdrawn rights as they stand now, so a
    /// withdrawal made after the proposal is shown too.
    fn name_withdrawn(&self, card: &mut CardItem) -> Result<(), EngineError> {
        if card.state != "pending" {
            return Ok(());
        }
        let Some(change) = card
            .change
            .as_mut()
            .filter(|change| change.target_kind == "workflow")
        else {
            return Ok(());
        };
        let definition = serde_json::from_str(&change.definition)
            .map_err(|_| EngineError::Store("a card's definition is not JSON".into()))?;
        change.reading_tools = self.reading_tools(&change.definition);
        change.withdrawn_rights = self
            .store
            .withdrawn_workflow_rights(change.target_id.clone(), definition)?;
        Ok(())
    }

    /// Answer card `card_id` with `option` (one of its options, or `refuse`), naming the binding
    /// the owner was shown, from `surface`. The caller authenticated the owner. A change card
    /// that asks for withdrawn rights is not approved this way: see
    /// [`Engine::answer_card_restoring`].
    pub async fn answer_card(
        &self,
        card_id: &str,
        binding: &str,
        option: &str,
        surface: Surface,
    ) -> Result<CardAnswered, EngineError> {
        self.answer_card_restoring(card_id, binding, option, surface, Vec::new())
            .await
    }

    /// [`Engine::answer_card`] by an owner who was shown `restores`, the card's withdrawn
    /// rights: an approval gives exactly those back, and is refused as changed when they are no
    /// longer the withdrawn ones.
    pub async fn answer_card_restoring(
        &self,
        card_id: &str,
        binding: &str,
        option: &str,
        surface: Surface,
        restores: Vec<WithdrawnRight>,
    ) -> Result<CardAnswered, EngineError> {
        let answer = if option == REFUSE {
            Answer::Refuse
        } else {
            Answer::Option(option.to_owned())
        };
        let answering = Answering {
            card_id: card_id.to_owned(),
            binding: binding.to_owned(),
            answer,
            surface,
        };
        self.record_answer(answering, restores).await
    }

    /// « Ignorer » on a workflow's question: its run goes on without his agreement.
    pub async fn ignore_card(
        &self,
        card_id: &str,
        binding: &str,
        surface: Surface,
    ) -> Result<CardAnswered, EngineError> {
        let answering = Answering {
            card_id: card_id.to_owned(),
            binding: binding.to_owned(),
            answer: Answer::Ignore,
            surface,
        };
        self.record_answer(answering, Vec::new()).await
    }

    async fn record_answer(
        &self,
        answering: Answering,
        restores: Vec<WithdrawnRight>,
    ) -> Result<CardAnswered, EngineError> {
        // An extension's data is tried first, and held until the answer is recorded.
        let prepared = match &answering.answer {
            Answer::Option(option) => {
                let (card, binding) = (&answering.card_id, &answering.binding);
                self.prepare_extension(card, binding, option).await?
            }
            Answer::Refuse | Answer::Ignore => Ok(None),
        };
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(message) => {
                return Ok(CardAnswered::Rejected(vec![Diagnostic {
                    code: "extension_data".into(),
                    path: String::new(),
                    step_id: None,
                    message,
                }]));
            }
        };
        let (store, clock, host) = (self.store.clone(), self.clock.clone(), self.host());
        let recorded = async move {
            let result = store
                .answer_restoring(answering, restores, clock, host)
                .await?;
            if let (Some(prepared), Answered::Card(AnswerOutcome::Accepted(_))) =
                (prepared, &result.answered)
            {
                prepared.commit();
            }
            Ok::<_, EngineError>(result)
        };
        // On its own: the page that asked may go away at any moment, and an extension's data must
        // then still follow the answer that was recorded.
        let AnswerResult { answered, card } = tokio::spawn(recorded)
            .await
            .map_err(|_| EngineError::Store("the answer stopped before its end".into()))??;
        // Committed: a workflow activated now may wait for a clock instant the worker does not
        // know yet.
        self.clocks.notify_one();
        self.crons.notify_one();
        // An answered step card resumes its run (the store moved it to `queued`): the event-run
        // worker drives it, never here, so the owner's answer is not held up by the run.
        let step_card = card
            .as_ref()
            .is_some_and(|record| matches!(record.item.subject, CardSubject::Step { .. }));
        if step_card {
            self.answers.notify_one();
        }
        // The card as the answer's own transaction left it: no later read on this thread.
        let card = || {
            let mut item = card
                .clone()
                .map(|record| Box::new(render(record)))
                .ok_or_else(|| {
                    EngineError::Store("an answered card could not be read back".into())
                })?;
            self.complete(std::slice::from_mut(&mut item))?;
            Ok::<_, EngineError>(item)
        };
        Ok(match answered {
            Answered::Card(outcome) => match outcome {
                AnswerOutcome::Accepted(_) => CardAnswered::Answered(card()?),
                AnswerOutcome::AlreadyAnswered { .. } | AnswerOutcome::Expired => {
                    CardAnswered::NotPending(card()?)
                }
                AnswerOutcome::Changed => CardAnswered::Changed(card()?),
                AnswerOutcome::Withdrawn { .. } => CardAnswered::Withdrawn(card()?),
                AnswerOutcome::UnknownOption => CardAnswered::UnknownOption,
                AnswerOutcome::Missing => CardAnswered::Missing,
                AnswerOutcome::InvalidClock => {
                    return Err(EngineError::Store("the clock is out of range".into()));
                }
            },
            Answered::StaleBase => CardAnswered::StaleBase(card()?),
            Answered::Invalidated => CardAnswered::Invalidated(card()?),
            Answered::Rejected(errors) => CardAnswered::Rejected(errors),
        })
    }
}

pub(super) fn proposal(proposed: Proposed) -> Result<Proposal, EngineError> {
    match proposed {
        Proposed::Invalid(errors) => Ok(Proposal::Invalid(errors)),
        Proposed::Card {
            record,
            version,
            reused,
        } => Ok(Proposal::Proposed {
            card: Box::new(render(*record)),
            version: u64::try_from(version)
                .map_err(|_| EngineError::Store("a negative version".into()))?,
            reused,
        }),
    }
}

/// The event kinds a definition subscribes to, in order.
fn subscriptions(value: &Value) -> Vec<KindRef> {
    value["subscribe"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let (kind, version) = s["event"].as_str()?.rsplit_once('@')?;
            Some(KindRef {
                kind: kind.to_owned(),
                version: version.parse().ok()?,
            })
        })
        .collect()
}

/// A stored card as the API shows it: a change card carries its change, rendered from the stored
/// version only when those bytes still hash to the digest the card is bound to.
pub(super) fn render(record: CardRecord) -> CardItem {
    let CardRecord { mut item, change } = record;
    item.change = change.and_then(|change| change_view(&item, change));
    if matches!(item.subject, CardSubject::Step { .. }) {
        item.display = item.request.get("context").map(display::of_data);
        if let Some(list) = chosen_from(&item.request) {
            item.display.get_or_insert_default().blocks.push(list);
        }
    }
    item
}

/// The list a question has the owner pick from, as frozen with its card.
fn chosen_from(request: &Value) -> Option<assistant_api::display::Block> {
    let shown = request.pointer("/choose/shown")?;
    serde_json::from_value(
        serde_json::json!({"type": "list", "numbered": true, "exact": true, "items": shown}),
    )
    .ok()
}

fn change_view(item: &CardItem, change: StoredChange) -> Option<CardChange> {
    let value = crate::store::definitions::intact(&change.definition, &change.stored_hash)?;
    if change.proposed_hash != change.stored_hash
        || item.request["proposed_hash"] != change.stored_hash.as_str()
    {
        return None;
    }
    if change.target_kind == crate::extensions::KIND {
        return extension_view(item, change, &value);
    }
    let base = change
        .base_definition
        .as_deref()
        .and_then(|text| definitions::parse(text.as_bytes()).ok())
        .map(|(base, _)| base);
    let read = |value: &Value| match (change.target_kind.as_str(), value["kind"].as_str()) {
        ("workflow", Some("workflow")) => {
            let (starts, does) = workflows::reading(value, &subscriptions(value));
            Some((
                workflows::sentence(value, &subscriptions(value)),
                starts,
                does,
            ))
        }
        (kind, Some(crate::source::KIND)) if kind == crate::source::TARGET_KIND => {
            let (starts, does) = crate::source::reading(value);
            Some((crate::source::sentence(value), starts, does))
        }
        _ => None,
    };
    let (sentence, starts, does) = read(&value)?;
    // Approving a version does not bring a retired workflow back.
    let retired = change.target_retired && item.state == "pending";
    let sentence = if retired {
        format!(
            "{sentence} Ce workflow est retiré : approuver cette version ne le remet pas en service."
        )
    } else {
        sentence
    };
    let base_sentence = base
        .as_ref()
        .and_then(read)
        .map(|(sentence, _, _)| sentence);
    let schedule = (change.target_kind == crate::source::TARGET_KIND)
        .then(|| crate::source::schedule_sentence(&value))
        .flatten();
    Some(CardChange {
        target_kind: change.target_kind,
        target_id: change.target_id,
        version: u64::try_from(change.version).ok()?,
        base_version: change.base_version.and_then(|v| u64::try_from(v).ok()),
        proposed_hash: change.proposed_hash,
        rights_delta: item
            .request
            .get("rights_delta")
            .cloned()
            .unwrap_or(Value::Null),
        affected_readers: None,
        sentence,
        does,
        starts,
        base_sentence,
        retired,
        schedule,
        definition: serde_json::to_string_pretty(&value).ok()?,
        withdrawn_rights: Vec::new(),
        reading_tools: Vec::new(),
        base_definition: base.and_then(|base| serde_json::to_string_pretty(&base).ok()),
        test_report: None,
    })
}

/// An extension's change in a list of cards: its sentence. Its files, its rights and its displays
/// are read apart ([`Engine::proposed_extension`]): they weigh up to a quarter of a megabyte.
fn extension_view(item: &CardItem, change: StoredChange, value: &Value) -> Option<CardChange> {
    let title = value["title"].as_str().unwrap_or_default();
    let does = display::visible(item.request["sentence"].as_str().unwrap_or_default());
    let removed = value["removed"] == true;
    let starts = match (removed, change.base_version) {
        _ if value["aside"].is_string() => format!(
            "Remet des données de côté dans l’extension « {} ».",
            display::visible(title)
        ),
        (true, _) => format!("Retire l’extension « {} ».", display::visible(title)),
        (_, None) => format!("Nouvelle extension « {} ».", display::visible(title)),
        (_, Some(base)) => format!(
            "Extension « {} », version {} à la place de la {base}.",
            display::visible(title),
            change.version
        ),
    };
    Some(CardChange {
        target_kind: change.target_kind,
        target_id: change.target_id,
        version: u64::try_from(change.version).ok()?,
        base_version: change.base_version.and_then(|v| u64::try_from(v).ok()),
        proposed_hash: change.proposed_hash,
        rights_delta: Value::Null,
        affected_readers: None,
        sentence: format!("{starts} {does}"),
        does,
        starts,
        base_sentence: None,
        retired: false,
        schedule: None,
        definition: serde_json::to_string_pretty(value).ok()?,
        withdrawn_rights: Vec::new(),
        reading_tools: Vec::new(),
        base_definition: None,
        test_report: None,
    })
}

#[cfg(test)]
mod tests;
