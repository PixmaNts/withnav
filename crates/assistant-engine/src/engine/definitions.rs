//! Workflow and source versions as the owner accepts them: a definition is proposed, the engine
//! stores it as one numbered version with its proposal, and accepting that proposal activates
//! exactly that version or nothing. Here too, what an extension's card and a question show.

use crate::ids::fresh_id;
use assistant_api::web::{
    CallableWorkflowItem, CardItem, CardQuery, CardSubject, DefinitionChange, Diagnostic, KindRef,
    Page, SourceItem, WithdrawnRight, WorkflowVersionItem,
};
use assistant_core::{definitions, display};
use serde_json::Value;

use super::query::{cursor, diagnostic, limit};
use super::{Engine, EngineError, workflows};
use crate::cards::{Answer, AnswerOutcome, Answering, REFUSE, Surface};
use crate::store::cards::{AnswerResult, Answered};
use crate::store::definitions::{Author, OfferedDefinition, Proposed, RolledBack, callable};
use crate::store::views::{CardFilter, CardRecord, StoredChange};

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
    /// The version waits under this proposal. `reused` when the same definition already did.
    Proposed {
        proposal: String,
        version: u64,
        reused: bool,
    },
    /// Refused, nothing stored: one diagnostic per problem, with its path and step id.
    Invalid(Vec<Diagnostic>),
}

/// What a proposal of a version offers, as it stands now.
#[derive(Clone, Debug, PartialEq)]
pub struct Offered {
    pub change: DefinitionChange,
    /// Why it can no longer be accepted; empty when it can, and once it is settled.
    pub problems: Vec<Diagnostic>,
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
    /// The extension gained an active version since the proposal: the card is withdrawn.
    StaleBase(Box<CardItem>),
    /// The stored version no longer matches the card: withdrawn.
    Invalidated(Box<CardItem>),
    /// The extension's data could not be prepared: nothing changed and the card is still pending.
    Rejected(Vec<Diagnostic>),
    UnknownOption,
    Missing,
}

const CARD_STATES: &[&str] = &[
    "pending",
    "approved",
    "refused",
    "ignored",
    "expired",
    "withdrawn",
];

impl Engine {
    /// Cards, newest first, filtered by state.
    pub fn cards(&self, query: &CardQuery) -> Result<Page<CardItem>, EngineError> {
        let mut errors = Vec::new();
        if let Some(state) = &query.state
            && !CARD_STATES.contains(&state.as_str())
        {
            errors.push(diagnostic("state", "unknown card state"));
        }
        let after = cursor(query.cursor.as_deref(), &mut errors);
        let limit = limit(query.limit, &mut errors);
        if !errors.is_empty() {
            return Err(EngineError::Invalid(errors));
        }
        let page = self.store.card_page(CardFilter {
            state: query.state.clone(),
            after,
            limit,
        })?;
        Ok(Page {
            items: page.items.into_iter().map(render).collect(),
            next_cursor: page.next_cursor,
            watermark: page.watermark,
        })
    }

    pub fn card(&self, id: &str) -> Result<Option<CardItem>, EngineError> {
        Ok(self.store.card_detail(id.to_owned())?.map(render))
    }

    /// The MCP tools the agent steps of `definition` list that the host knows to only read.
    fn reading_tools(&self, definition: &Value) -> Vec<String> {
        use assistant_core::definitions::{blocks, validator::AGENT_MCP_TOOL_PREFIX};
        let tools = self.tools.read().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(tools) = tools else {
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

    /// Propose `bytes`, the JSON text of a lang 1 definition, by `persona` in `conversation`: a
    /// workflow, new or a new version of the one its id names, or when `source` one fixed https
    /// fetch on a cron schedule, whose acceptance installs the event kind `source.<id>@1`. The
    /// bytes go to the strict parser as they are: duplicate keys and fractional numbers are
    /// refused there, never folded by an earlier decoding.
    pub async fn propose_in(
        &self,
        source: bool,
        bytes: Vec<u8>,
        persona: &str,
        conversation: &str,
    ) -> Result<Proposal, EngineError> {
        let author = (persona.to_owned(), conversation.to_owned());
        self.propose_definition(source, bytes, Some(author), None)
            .await
    }

    pub(super) async fn propose_workflow_replacement(
        &self,
        bytes: Vec<u8>,
        id: String,
        version: u64,
    ) -> Result<Proposal, EngineError> {
        self.propose_definition(false, bytes, None, Some((id, version)))
            .await
    }

    pub(crate) async fn propose_definition(
        &self,
        source: bool,
        bytes: Vec<u8>,
        author: Option<Author>,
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
        let id = fresh_id("proposal", self.clock.now());
        let (clock, host) = (self.clock.clone(), self.host());
        let proposed = if source {
            self.store
                .propose_source(bytes, id, author, clock, host)
                .await?
        } else {
            self.store
                .propose_workflow(bytes, id, author, clock, host, base)
                .await?
        };
        proposal(proposed)
    }

    /// What proposal `id` offers as it stands now; `None` when it is no proposal of a version.
    pub fn proposed_definition(&self, id: &str) -> Result<Option<Offered>, EngineError> {
        let offered = self
            .store
            .offered_definition(id.to_owned(), self.host(), self.now_ms())?;
        let Some(mut offered) = offered else {
            return Ok(None);
        };
        let problems = std::mem::take(&mut offered.problems);
        let mut change = self.change_of(offered)?;
        change.test_report = self.test_report(id);
        Ok(Some(Offered { change, problems }))
    }

    /// Activate the version proposal `id` offers and settle it, or say why it cannot be, changing
    /// nothing. The caller authenticated the owner; `restores` are the withdrawn rights he was
    /// shown, which this gives back to the version.
    pub async fn accept_definition(
        &self,
        id: &str,
        restores: Vec<WithdrawnRight>,
    ) -> Result<Result<(), Vec<Diagnostic>>, EngineError> {
        let accepted = self
            .store
            .accept_definition(id.to_owned(), restores, self.clock.clone(), self.host())
            .await?;
        // A workflow activated now may wait for a clock instant the worker does not know yet.
        self.clocks.notify_one();
        self.crons.notify_one();
        Ok(accepted)
    }

    /// What an offered version shows: its sentences and rights against the version it replaces,
    /// and what of the home as it stands now bears on it.
    fn change_of(&self, offered: OfferedDefinition) -> Result<DefinitionChange, EngineError> {
        let parse = |text: &str| {
            definitions::parse(text.as_bytes())
                .map(|(value, _)| value)
                .map_err(|_| EngineError::Store("a proposed definition no longer parses".into()))
        };
        let value = parse(&offered.definition)?;
        let base = offered.base_definition.as_deref().map(parse).transpose()?;
        let source = offered.target_kind == crate::source::TARGET_KIND;
        let read = |value: &Value| {
            if source {
                let (starts, does) = crate::source::reading(value);
                (crate::source::sentence(value), starts, does)
            } else {
                let (starts, does) = workflows::reading(value, &subscriptions(value));
                (
                    workflows::sentence(value, &subscriptions(value)),
                    starts,
                    does,
                )
            }
        };
        let (mut sentence, starts, does) = read(&value);
        // Accepting a version does not bring a retired workflow back.
        if offered.retired {
            sentence.push_str(
                " Ce workflow est retiré : accepter cette version ne le remet pas en service.",
            );
        }
        let pretty = |value: &Value| {
            serde_json::to_string_pretty(value)
                .map_err(|_| EngineError::Store("a definition is plain JSON".into()))
        };
        // A home that cannot be read this way still shows the change, which says so.
        let affected_readers = self
            .store
            .readers()
            .inspect_err(|error| tracing::warn!(%error, "reading the workflows a change affects"))
            .ok()
            .map(|readers| {
                readers
                    .iter()
                    .filter(|reader| reader.reads(offered.target_kind, &offered.target_id))
                    .map(|reader| reader.id.clone())
                    .collect()
            });
        let withdrawn_rights = if source {
            Vec::new()
        } else {
            self.store
                .withdrawn_workflow_rights(offered.target_id.clone(), value.clone())?
        };
        Ok(DefinitionChange {
            target_kind: offered.target_kind.to_owned(),
            target_id: offered.target_id,
            version: u64::try_from(offered.version)
                .map_err(|_| EngineError::Store("a negative version".into()))?,
            base_version: offered.base_version.and_then(|v| u64::try_from(v).ok()),
            proposed_hash: hex::encode(
                assistant_core::canonical::encode(&value)
                    .map_err(|_| EngineError::Store("a definition is plain JSON".into()))?
                    .sha256,
            ),
            rights_delta: callable::rights_delta(base.as_ref(), &value).to_value(),
            affected_readers,
            sentence,
            does,
            starts,
            base_sentence: base.as_ref().map(|base| read(base).0),
            retired: offered.retired,
            schedule: source
                .then(|| crate::source::schedule_sentence(&value))
                .flatten(),
            definition: pretty(&value)?,
            withdrawn_rights,
            reading_tools: self.reading_tools(&value),
            base_definition: base.as_ref().map(pretty).transpose()?,
            test_report: None,
        })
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
    /// one: the stored canonical definition goes through the same validation, proposal and
    /// acceptance as any modification. Nothing activates before the owner accepts, and no version
    /// is deleted or rewritten.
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
        let proposal_id = fresh_id("proposal", self.clock.now());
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
                proposal_id,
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
            RolledBack::Proposed(proposed) => proposal(proposed),
        }
    }

    /// Workflow `id`'s stored versions, newest first, as metadata (never the definition): `None`
    /// when no workflow has this id.
    pub fn workflow_versions(
        &self,
        id: &str,
    ) -> Result<Option<Vec<WorkflowVersionItem>>, EngineError> {
        let Some(stored) = self.store.workflow_versions(id.to_owned())? else {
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
                    state: row.state,
                    created_at: row.proposed_at,
                })
                .collect(),
        ))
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

    /// Answer card `card_id` with `option` (one of its options, or `refuse`), naming the binding
    /// the owner was shown, from `surface`. The caller authenticated the owner.
    pub async fn answer_card(
        &self,
        card_id: &str,
        binding: &str,
        option: &str,
        surface: Surface,
    ) -> Result<CardAnswered, EngineError> {
        let answer = if option == REFUSE {
            Answer::Refuse
        } else {
            Answer::Option(option.to_owned())
        };
        self.record_answer(Answering {
            card_id: card_id.to_owned(),
            binding: binding.to_owned(),
            answer,
            surface,
        })
        .await
    }

    /// [`Engine::answer_card`] for an answer already read, « Ignorer » included.
    pub async fn record_answer(&self, answering: Answering) -> Result<CardAnswered, EngineError> {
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
        let (store, clock) = (self.store.clone(), self.clock.clone());
        let recorded = async move {
            let result = store.answer_card(answering, clock).await?;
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
        // Committed: an extension's rendez-vous may be due before the worker expects it.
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
            card.clone()
                .map(|record| Box::new(render(record)))
                .ok_or_else(|| EngineError::Store("an answered card could not be read back".into()))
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
        })
    }
}

fn proposal(proposed: Proposed) -> Result<Proposal, EngineError> {
    match proposed {
        Proposed::Invalid(errors) => Ok(Proposal::Invalid(errors)),
        Proposed::Waiting {
            proposal,
            version,
            reused,
        } => Ok(Proposal::Proposed {
            proposal,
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

/// A stored card as the API shows it: a change card carries its extension's change, rendered
/// from the stored version only when those bytes still hash to the digest the card is bound to.
pub(super) fn render(record: CardRecord) -> CardItem {
    let CardRecord { mut item, change } = record;
    item.change = change.and_then(|change| extension_view(&item, change));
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

/// An extension's change in a list of cards: its sentence. Its files, its rights and its displays
/// are read apart ([`Engine::proposed_extension`]): they weigh up to a quarter of a megabyte.
fn extension_view(item: &CardItem, change: StoredChange) -> Option<DefinitionChange> {
    let value = crate::store::definitions::intact(&change.definition, &change.stored_hash)?;
    if change.proposed_hash != change.stored_hash
        || item.request["proposed_hash"] != change.stored_hash.as_str()
    {
        return None;
    }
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
    Some(DefinitionChange {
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
        definition: serde_json::to_string_pretty(&value).ok()?,
        withdrawn_rights: Vec::new(),
        reading_tools: Vec::new(),
        base_definition: None,
        test_report: None,
    })
}

#[cfg(test)]
mod tests;
