//! Conversations with the personas: the owner's messages from the web app (Ask) and from
//! Telegram, each persona's answer, and the durable queue between them.
//!
//! One conversation per persona. The Coordinator's is shared by the web app's Ask and Telegram's
//! General topic; Budget's, Ops' and Shopper's by their own topics.
//!
//! Each owner message is recorded and answered at most once, across restarts. Tool calls are
//! not exactly once: a turn is not a transaction, so the dispatcher never reruns one that may
//! have called a tool with effects, and tells the owner when the outcome is unknown.
//!
//! 1. **Admission.** An owner message and its dispatch row commit in one transaction keyed by
//!    the channel's identity of the message (the Telegram inbox sequence, or the web client's
//!    id). Admitting the same message again changes nothing, so the Telegram inbox entry is
//!    acknowledged only after this commit and a replay after a crash is harmless.
//! 2. **Answer.** The persona's answer, the single decision a blocked action becomes, the
//!    Telegram reply for the same topic and the dispatch's completion commit in one
//!    transaction, guarded by the dispatch still being pending.
//!
//! Between the two, the turn runs outside any transaction, so a durable mark is committed before
//! it is sent (with whether the persona holds a tool a rerun could repeat, see
//! `PersonaHost::may_have_effects`), and likewise before an owner's permission answer is passed
//! to a session. After a restart, or when a turn ends without its end being seen:
//!
//! - a turn that never reached its session is retried (nothing ran);
//! - a turn of a persona without such a tool is asked again (only the model is asked twice);
//! - a turn of a persona with one, or one that is known to have called such a tool, is ended
//!   with a notice: what ran is unknown, or named, and nothing is rerun;
//! - a held call whose answer was not yet passed on did not run, and the owner is told so; one
//!   whose answer was being passed on may have run, and the owner is told its outcome is unknown.
//!
//! The Telegram send itself is at most once: a send whose outcome is unknown is reported as
//! ambiguous by the gateway and not repeated.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use withnav_harness::session::SessionId;

use crate::domain::{
    self, Decision, DecisionStatus, DomainStore, Error, Persona as PersonaRecord, WorkItem,
};
use crate::gateway::telegram::{self, ReplyTarget, TelegramGateway};
use crate::host::HostError;
use crate::host::PermissionAsk;
use crate::persona_host::{OwnerText, PersonaHost};
use crate::personas::{DECISION_MARKER, Persona};

/// The entity kind of a conversation message in `work.db`; its event is `message.created`.
pub const MESSAGE: &str = "message";
/// The longest owner message accepted, in characters.
pub const MAX_TEXT: usize = 8000;
/// Model attempts per owner message before it is answered with a failure notice.
pub const MAX_ATTEMPTS: u32 = 3;
/// The first retry delay, doubled after each failed attempt.
const RETRY_MS: i64 = 30_000;

/// Who wrote a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Author {
    Owner,
    Persona,
}

/// One message of a persona's conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    /// The persona whose conversation this is: `coordinator`, `budget`, `ops` or `shopper`.
    pub thread: String,
    pub author: Author,
    /// The persona that answered, or the persona the owner wrote to.
    pub persona_id: String,
    /// The channel the owner's message came from (`web` or `telegram`); an answer carries its
    /// question's.
    pub via: String,
    pub text: String,
    /// The owner message an answer answers.
    pub reply_to: Option<String>,
    /// The decision a blocked action became, asked of the owner instead of performed.
    pub decision_id: Option<String>,
    /// The persona could not answer: the text is a notice, not a model answer.
    pub failed: bool,
    pub at: i64,
}

/// Where an owner message came from, with its identity on that channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Channel {
    /// The authenticated web API. `client_id` makes a retried POST idempotent.
    Web { client_id: Option<String> },
    /// An authenticated owner instruction from the Telegram gateway's inbox.
    Telegram { sequence: i64, target: ReplyTarget },
}

impl Channel {
    fn via(&self) -> &'static str {
        match self {
            Self::Web { .. } => "web",
            Self::Telegram { .. } => "telegram",
        }
    }

    fn key(&self) -> Result<String, Error> {
        match self {
            Self::Web {
                client_id: Some(id),
            } => {
                if id.is_empty()
                    || id.len() > 64
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                {
                    return Err(Error::Invalid(
                        "client_id must be 1-64 letters, digits, '-' or '_'".into(),
                    ));
                }
                Ok(format!("web-{id}"))
            }
            Self::Web { client_id: None } => Ok(format!("web-{}", ulid::Ulid::generate())),
            Self::Telegram { sequence, .. } => Ok(format!("telegram-{sequence}")),
        }
    }
}

/// An owner message awaiting its persona's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dispatch {
    pub key: String,
    pub persona: Persona,
    pub owner_message: String,
    pub text: String,
    pub via: String,
    pub target: Option<ReplyTarget>,
    pub attempts: u32,
}

/// The result of admitting an owner message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Admitted {
    pub message: Message,
    /// `false` when this channel identity was admitted before: nothing changed.
    pub new: bool,
}

/// The conversations and their dispatch queue, in `work.db`.
pub struct Conversations {
    store: DomainStore,
}

fn now_ms() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000)
        .unwrap_or(i64::MAX)
}

impl Conversations {
    pub fn open(path: &Path) -> Result<Self, Error> {
        let store = DomainStore::open(path)?;
        store.connection().execute_batch(
            "CREATE TABLE IF NOT EXISTS assistant_ask_dispatch (
                key TEXT PRIMARY KEY, persona TEXT NOT NULL, owner_message TEXT NOT NULL,
                text TEXT NOT NULL, via TEXT NOT NULL, target TEXT,
                state TEXT NOT NULL DEFAULT 'pending'
                    CHECK (state IN ('pending','waiting','done','failed')),
                attempts INTEGER NOT NULL DEFAULT 0, next_at INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL, reply_message TEXT,
                started INTEGER NOT NULL DEFAULT 0, effects INTEGER NOT NULL DEFAULT 0);
             CREATE INDEX IF NOT EXISTS assistant_ask_dispatch_due
                ON assistant_ask_dispatch(state, next_at);
             CREATE TABLE IF NOT EXISTS assistant_ask_permission (
                decision_id TEXT PRIMARY KEY, dispatch_key TEXT NOT NULL, session_id TEXT NOT NULL,
                ask TEXT NOT NULL, tools_before TEXT NOT NULL DEFAULT '[]',
                answering INTEGER NOT NULL DEFAULT 0,
                state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open','settled')));
             CREATE TABLE IF NOT EXISTS assistant_persona_session (
                persona TEXT PRIMARY KEY, session_id TEXT NOT NULL);",
        )?;
        Ok(Self { store })
    }

    /// Records the owner's `text` to `persona` and queues it for an answer, once per channel
    /// identity. The caller has authenticated the channel.
    pub fn admit(
        &mut self,
        persona: Persona,
        channel: &Channel,
        text: &str,
        now: i64,
    ) -> Result<Admitted, Error> {
        let text = text.trim();
        if text.is_empty() {
            return Err(Error::Invalid("text cannot be empty".into()));
        }
        if text.chars().count() > MAX_TEXT {
            return Err(Error::Invalid(format!(
                "text is longer than {MAX_TEXT} characters"
            )));
        }
        let key = channel.key()?;
        let target = match channel {
            Channel::Telegram { target, .. } => Some(serde_json::to_string(target)?),
            Channel::Web { .. } => None,
        };
        self.store.transact(|tx| {
            let existing: Option<String> = tx
                .query_row(
                    "SELECT owner_message FROM assistant_ask_dispatch WHERE key=?",
                    [&key],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(id) = existing {
                let (message, _) = domain::get_required::<Message>(tx, MESSAGE, &id)?;
                return Ok(Admitted {
                    message,
                    new: false,
                });
            }
            let message = Message {
                id: ulid::Ulid::generate().to_string(),
                thread: persona.id().into(),
                author: Author::Owner,
                persona_id: persona.id().into(),
                via: channel.via().into(),
                text: text.into(),
                reply_to: None,
                decision_id: None,
                failed: false,
                at: now,
            };
            tx.execute(
                "INSERT INTO assistant_ask_dispatch(key,persona,owner_message,text,via,target,created_at)
                 VALUES (?,?,?,?,?,?,?)",
                params![key, persona.id(), message.id, text, channel.via(), target, now],
            )?;
            domain::insert(tx, MESSAGE, &message.id, Some(persona.id()), &message, now)?;
            if text.eq_ignore_ascii_case("paid")
                && (persona == Persona::Budget
                    || (persona == Persona::Coordinator && matches!(channel, Channel::Web { .. })))
            {
                let owner = crate::workflow::OwnerGrant::authenticated(channel.via())
                    .ok_or_else(|| Error::Invalid("invalid authenticated surface".into()))?;
                let result = crate::workflow::runtime::paid_instruction_in(tx, &owner, &key, now)
                    .map_err(|error| match error {
                        crate::workflow::WorkflowError::Domain(error) => error,
                        other => Error::Invalid(other.to_string()),
                    })?;
                use crate::workflow::runtime::PaidInstruction;
                let (reply_text, decision_id) = match result {
                    PaidInstruction::Paid(title) => (format!("Marked {title} as paid."), None),
                    PaidInstruction::Question(id) => ("Which bill did you pay? Choose in Needs you or in the Budget topic.".into(), Some(id)),
                    PaidInstruction::NoBills => ("There are no open tracked Budget bills to mark paid.".into(), None),
                    PaidInstruction::Refused(reason) => (format!("I could not mark a bill paid: {reason}. Nothing was changed."), None),
                };
                let reply = Message {
                    id: ulid::Ulid::generate().to_string(), thread: persona.id().into(),
                    author: Author::Persona, persona_id: "budget".into(), via: channel.via().into(),
                    text: reply_text.clone(), reply_to: Some(message.id.clone()), decision_id,
                    failed: false, at: now,
                };
                tx.execute("UPDATE assistant_ask_dispatch SET state='done', reply_message=? WHERE key=?", params![reply.id, key])?;
                domain::insert(tx, MESSAGE, &reply.id, Some(persona.id()), &reply, now)?;
                if let Channel::Telegram { target, .. } = channel {
                    telegram::enqueue_reply_in(tx, &format!("ask:{key}"), *target, &reply_text)?;
                }
            }
            Ok(Admitted { message, new: true })
        })
    }

    /// `persona`'s conversation, oldest first.
    pub fn thread(&self, persona: Persona) -> Result<Vec<Message>, Error> {
        domain::list(self.store.connection(), MESSAGE, Some(persona.id()))
    }

    /// The owner messages to `persona` still waiting for an answer, including those held on a
    /// permission question.
    pub fn awaiting(&self, persona: Persona) -> Result<Vec<String>, Error> {
        let mut stmt = self.store.connection().prepare(
            "SELECT owner_message FROM assistant_ask_dispatch
             WHERE persona=? AND state IN ('pending','waiting') ORDER BY created_at, key",
        )?;
        let rows = stmt.query_map([persona.id()], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Dispatches due at `now`, oldest first.
    pub fn due(&self, now: i64, limit: u32) -> Result<Vec<Dispatch>, Error> {
        let mut stmt = self.store.connection().prepare(
            "SELECT key,persona,owner_message,text,via,target,attempts FROM assistant_ask_dispatch
             WHERE state='pending' AND next_at<=? ORDER BY created_at, key LIMIT ?",
        )?;
        let rows = stmt.query_map(params![now, limit], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, u32>(6)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (key, persona, owner_message, text, via, target, attempts) = row?;
            let persona = Persona::conversational(&persona)
                .ok_or_else(|| Error::Invalid(format!("unknown persona {persona}")))?;
            out.push(Dispatch {
                key,
                persona,
                owner_message,
                text,
                via,
                target: target.map(|t| serde_json::from_str(&t)).transpose()?,
                attempts,
            });
        }
        Ok(out)
    }

    pub fn session(&self, persona: Persona) -> Result<Option<SessionId>, Error> {
        let id: Option<String> = self
            .store
            .connection()
            .query_row(
                "SELECT session_id FROM assistant_persona_session WHERE persona=?",
                [persona.id()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(id.and_then(|id| id.parse().ok()))
    }

    pub fn set_session(&self, persona: Persona, id: SessionId) -> Result<(), Error> {
        self.store.connection().execute(
            "INSERT INTO assistant_persona_session VALUES (?1,?2)
             ON CONFLICT(persona) DO UPDATE SET session_id=?2",
            params![persona.id(), id.to_string()],
        )?;
        Ok(())
    }

    /// Records `answer` to `dispatch`, once. A trailing decision line becomes one pending
    /// decision for the owner; nothing is performed. Returns `None` when the dispatch was
    /// already answered.
    pub fn answer(
        &mut self,
        dispatch: &Dispatch,
        answer: &str,
        now: i64,
    ) -> Result<Option<Message>, Error> {
        self.store
            .transact(|tx| answer_in(tx, dispatch, answer, now))
    }

    /// Counts a failed attempt. After [`MAX_ATTEMPTS`] the owner is told, once, that no answer
    /// came. Returns that notice when it was recorded.
    pub fn attempt_failed(
        &mut self,
        dispatch: &Dispatch,
        now: i64,
    ) -> Result<Option<Message>, Error> {
        let attempts = dispatch.attempts.saturating_add(1);
        if attempts < MAX_ATTEMPTS {
            let delay = RETRY_MS.saturating_mul(1 << attempts.min(10));
            self.store.connection().execute(
                "UPDATE assistant_ask_dispatch SET attempts=?, next_at=?, started=0 WHERE key=? AND state='pending'",
                params![attempts, now.saturating_add(delay), dispatch.key],
            )?;
            return Ok(None);
        }
        let text = format!(
            "{} could not answer this message: no model answer after {MAX_ATTEMPTS} attempts. Nothing was done; ask again later.",
            display_name(dispatch.persona)
        );
        self.store.transact(|tx| {
            let reply = reply_to(dispatch, text.clone(), true, now);
            if !claim(tx, dispatch, "failed", &reply.id)? {
                return Ok(None);
            }
            tx.execute(
                "UPDATE assistant_ask_dispatch SET attempts=? WHERE key=?",
                params![attempts, dispatch.key],
            )?;
            domain::insert(tx, MESSAGE, &reply.id, Some(&reply.thread), &reply, now)?;
            if let Some(target) = dispatch.target {
                telegram::enqueue_reply_in(tx, &format!("ask:{}", dispatch.key), target, &text)?;
            }
            Ok(Some(reply))
        })
    }

    /// Durably marks `dispatch` as having a turn in flight, before the turn is sent.
    /// `effects` says whether that turn can call a tool a rerun could repeat
    /// ([`PersonaHost::may_have_effects`]). A process that finds the mark after a restart
    /// cannot know whether such a call ran, so it never reruns the turn; see
    /// [`Dispatcher::open`]. Returns `false` when the dispatch is no longer pending.
    pub fn begin_turn(&self, dispatch: &Dispatch, effects: bool) -> Result<bool, Error> {
        Ok(self.store.connection().execute(
            "UPDATE assistant_ask_dispatch SET started=1, effects=? WHERE key=? AND state='pending'",
            params![effects, dispatch.key],
        )? == 1)
    }

    /// Ends `dispatch` with `notice` as its answer, once, without running anything again.
    pub fn give_up(
        &mut self,
        dispatch: &Dispatch,
        notice: &str,
        now: i64,
    ) -> Result<Option<Message>, Error> {
        self.store.transact(|tx| {
            let reply = reply_to(dispatch, notice.into(), true, now);
            if !claim(tx, dispatch, "failed", &reply.id)? {
                return Ok(None);
            }
            domain::insert(tx, MESSAGE, &reply.id, Some(&reply.thread), &reply, now)?;
            if let Some(target) = dispatch.target {
                telegram::enqueue_reply_in(tx, &format!("ask:{}", dispatch.key), target, notice)?;
            }
            Ok(Some(reply))
        })
    }

    /// Dispatches whose turn was in flight when the process stopped, with their `effects` flag.
    fn interrupted(&self) -> Result<Vec<(Dispatch, bool)>, Error> {
        let keys: Vec<(String, bool)> = {
            let mut stmt = self.store.connection().prepare(
                "SELECT key,effects FROM assistant_ask_dispatch WHERE state='pending' AND started=1",
            )?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        keys.into_iter()
            .map(|(key, effects)| Ok((self.dispatch(&key)?, effects)))
            .collect()
    }

    /// Lets `dispatch` run again: its interrupted turn could not have repeated an effect.
    fn requeue(&self, dispatch: &Dispatch) -> Result<(), Error> {
        self.store.connection().execute(
            "UPDATE assistant_ask_dispatch SET started=0 WHERE key=? AND state='pending'",
            [&dispatch.key],
        )?;
        Ok(())
    }

    /// Durably marks the owner's answer to `held` as being passed to its session, before it is.
    /// After a restart the mark means the call may have run.
    pub fn begin_answer(&self, held: &HeldCall) -> Result<bool, Error> {
        Ok(self.store.connection().execute(
            "UPDATE assistant_ask_permission SET answering=1 WHERE decision_id=? AND state='open'",
            [&held.decision_id],
        )? == 1)
    }

    /// Records that `dispatch`'s turn stopped on the permission request `ask` in `session`:
    /// one notice in the conversation, one pending decision for the owner (`Allow once`,
    /// `Deny`) and the same notice in the Telegram topic, in one transaction. The dispatch
    /// waits until the decision is answered; nothing runs before. Returns `None` when the
    /// dispatch was already settled.
    /// `tools_before` are the tools the turn had already started calling, so a restart can say
    /// what may have run.
    pub fn hold(
        &mut self,
        dispatch: &Dispatch,
        session: SessionId,
        ask: &PermissionAsk,
        tools_before: &[String],
        now: i64,
    ) -> Result<Option<Message>, Error> {
        let name = display_name(dispatch.persona);
        let reason: String = ask.reason.chars().take(300).collect();
        let title = format!("Let {name} use {}?", ask.tool);
        let earlier = effectful(tools_before);
        let ran = if earlier.is_empty() {
            "Nothing has run.".to_owned()
        } else {
            format!(
                "It already used {}; the call it asks about has not run.",
                earlier.join(", ")
            )
        };
        let text = format!(
            "{name} needs your permission before it continues: {reason}. {ran} Answer the question in Needs you or in this topic."
        );
        self.store.transact(|tx| {
            let moved = tx.execute(
                "UPDATE assistant_ask_dispatch SET state='waiting', started=0
                 WHERE key=? AND state IN ('pending','waiting')",
                [&dispatch.key],
            )?;
            if moved != 1 {
                return Ok(None);
            }
            let decision_id = format!("ask-permission-{}", ask.request_id);
            if domain::get::<Decision>(tx, "decision", &decision_id)?.is_some() {
                return Ok(None);
            }
            ask_question(
                tx,
                dispatch,
                Question {
                    item_id: format!("ask-permission-item-{}", ask.request_id),
                    decision_id: decision_id.clone(),
                    kind: "permission",
                    title: &title,
                    why: format!("{name} stopped before a tool call and waits for your answer."),
                    context: reason.clone(),
                    options: [ALLOW_ONCE, DENY],
                },
                now,
            )?;
            tx.execute(
                "INSERT INTO assistant_ask_permission(decision_id,dispatch_key,session_id,ask,tools_before)
                 VALUES (?,?,?,?,?)",
                params![
                    decision_id,
                    dispatch.key,
                    session.to_string(),
                    serde_json::to_string(ask)?,
                    serde_json::to_string(tools_before)?
                ],
            )?;
            let mut notice = reply_to(dispatch, text.clone(), false, now);
            notice.decision_id = Some(decision_id);
            domain::insert(tx, MESSAGE, &notice.id, Some(&notice.thread), &notice, now)?;
            if let Some(target) = dispatch.target {
                telegram::enqueue_reply_in(
                    tx,
                    &format!("ask:{}:permission:{}", dispatch.key, ask.request_id),
                    target,
                    &text,
                )?;
            }
            Ok(Some(notice))
        })
    }

    /// Open permission questions and the owner's answer to each, `None` while unanswered.
    pub fn held(&self) -> Result<Vec<(HeldCall, Option<String>)>, Error> {
        let conn = self.store.connection();
        type Row = (String, String, String, String, String, bool);
        let rows: Vec<Row> = {
            let mut stmt = conn.prepare(
                "SELECT decision_id,dispatch_key,session_id,ask,tools_before,answering
                 FROM assistant_ask_permission WHERE state='open' ORDER BY rowid",
            )?;
            stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?
        };
        let mut out = Vec::new();
        for (decision_id, key, session, ask, tools_before, answering) in rows {
            let dispatch = self.dispatch(&key)?;
            let session = session
                .parse()
                .map_err(|_| Error::Invalid("stored session id".into()))?;
            let decision = domain::get_required::<Decision>(conn, "decision", &decision_id)?.0;
            let answer = match decision.status {
                DecisionStatus::Answered => decision.answer,
                _ => None,
            };
            out.push((
                HeldCall {
                    decision_id,
                    dispatch,
                    session,
                    ask: serde_json::from_str(&ask)?,
                    tools_before: serde_json::from_str(&tools_before)?,
                    answering,
                },
                answer,
            ));
        }
        Ok(out)
    }

    fn dispatch(&self, key: &str) -> Result<Dispatch, Error> {
        let row = self.store.connection().query_row(
            "SELECT key,persona,owner_message,text,via,target,attempts FROM assistant_ask_dispatch WHERE key=?",
            [key],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, u32>(6)?,
                ))
            },
        )?;
        let (key, persona, owner_message, text, via, target, attempts) = row;
        Ok(Dispatch {
            key,
            persona: Persona::conversational(&persona)
                .ok_or_else(|| Error::Invalid(format!("unknown persona {persona}")))?,
            owner_message,
            text,
            via,
            target: target.map(|t| serde_json::from_str(&t)).transpose()?,
            attempts,
        })
    }

    /// Marks the permission question settled and closes its item. Call in the transaction
    /// that records what became of the held call.
    fn settle_held(tx: &Transaction<'_>, held: &HeldCall, now: i64) -> Result<bool, Error> {
        if tx.execute(
            "UPDATE assistant_ask_permission SET state='settled' WHERE decision_id=? AND state='open'",
            [&held.decision_id],
        )? != 1
        {
            return Ok(false);
        }
        let item = format!("ask-permission-item-{}", held.ask.request_id);
        if domain::get::<WorkItem>(tx, "item", &item)?.is_some_and(|(i, _)| !i.is_closed()) {
            domain::complete_item_in(tx, &item, "done", now)?;
        }
        Ok(true)
    }

    /// Records the end of a held call whose resumed turn did not answer (the session was
    /// stopped, the request is no longer waited on, or the turn failed): a pending question is
    /// withdrawn with `reason`, and the owner's message gets `notice` as its answer, once.
    pub fn expire_held(
        &mut self,
        held: &HeldCall,
        reason: &str,
        notice: &str,
        now: i64,
    ) -> Result<Option<Message>, Error> {
        self.store.transact(|tx| {
            if !Self::settle_held(tx, held, now)? {
                return Ok(None);
            }
            if domain::get::<Decision>(tx, "decision", &held.decision_id)?
                .is_some_and(|(d, _)| d.status == DecisionStatus::Pending)
            {
                domain::withdraw_decision_in(tx, &held.decision_id, reason, now)?;
            }
            let reply = reply_to(&held.dispatch, notice.into(), true, now);
            if !claim(tx, &held.dispatch, "failed", &reply.id)? {
                return Ok(None);
            }
            domain::insert(tx, MESSAGE, &reply.id, Some(&reply.thread), &reply, now)?;
            if let Some(target) = held.dispatch.target {
                telegram::enqueue_reply_in(
                    tx,
                    &format!("ask:{}", held.dispatch.key),
                    target,
                    notice,
                )?;
            }
            Ok(Some(reply))
        })
    }

    /// Records the resumed turn's answer to a held call, once, like [`Self::answer`].
    pub fn answer_held(
        &mut self,
        held: &HeldCall,
        answer: &str,
        now: i64,
    ) -> Result<Option<Message>, Error> {
        self.store.transact(|tx| {
            if !Self::settle_held(tx, held, now)? {
                return Ok(None);
            }
            answer_in(tx, &held.dispatch, answer, now)
        })
    }

    /// Tells the owner, once per inbox entry, why a Telegram message was not read.
    fn refuse(&mut self, sequence: i64, target: ReplyTarget, why: &str) -> Result<(), Error> {
        self.store.transact(|tx| {
            telegram::enqueue_reply_in(tx, &format!("ask-refused:{sequence}"), target, why)?;
            Ok(())
        })
    }
}

/// Records `answer` to `dispatch` in `tx`, once; see [`Conversations::answer`].
fn answer_in(
    tx: &Transaction<'_>,
    dispatch: &Dispatch,
    answer: &str,
    now: i64,
) -> Result<Option<Message>, Error> {
    let (visible, action) = split_decision(answer);
    let mut reply = reply_to(dispatch, visible.clone(), false, now);
    if !claim(tx, dispatch, "done", &reply.id)? {
        return Ok(None);
    }
    let mut telegram_text = visible;
    if let Some(action) = &action {
        let id = ask_owner(tx, dispatch, action, now)?;
        reply.decision_id = Some(id);
        telegram_text.push_str(&format!(
            "\n\nI have not done this. Decide in the web app or in this persona's topic: {action}"
        ));
    }
    domain::insert(tx, MESSAGE, &reply.id, Some(&reply.thread), &reply, now)?;
    if let Some(target) = dispatch.target {
        telegram::enqueue_reply_in(tx, &format!("ask:{}", dispatch.key), target, &telegram_text)?;
    }
    Ok(Some(reply))
}

fn reply_to(dispatch: &Dispatch, text: String, failed: bool, now: i64) -> Message {
    Message {
        id: ulid::Ulid::generate().to_string(),
        thread: dispatch.persona.id().into(),
        author: Author::Persona,
        persona_id: dispatch.persona.id().into(),
        via: dispatch.via.clone(),
        text,
        reply_to: Some(dispatch.owner_message.clone()),
        decision_id: None,
        failed,
        at: now,
    }
}

/// Moves `dispatch` from pending to `state`; `false` when another writer already did.
fn claim(
    tx: &Transaction<'_>,
    dispatch: &Dispatch,
    state: &str,
    reply: &str,
) -> Result<bool, Error> {
    Ok(tx.execute(
        "UPDATE assistant_ask_dispatch SET state=?, reply_message=?
         WHERE key=? AND state IN ('pending','waiting')",
        params![state, reply, dispatch.key],
    )? == 1)
}

fn display_name(persona: Persona) -> &'static str {
    match persona {
        Persona::Coordinator => "Coordinator",
        Persona::Budget => "Budget",
        Persona::Ops => "Ops",
        Persona::Shopper => "Shopper",
        Persona::Extraction => "Mail extraction",
    }
}

/// Splits a trailing [`DECISION_MARKER`] line from a persona's answer. Only the last nonempty
/// line counts, so the owner's own words quoted earlier cannot raise a decision.
pub fn split_decision(answer: &str) -> (String, Option<String>) {
    let trimmed = answer.trim_end();
    let (body, last) = match trimmed.rfind('\n') {
        Some(at) => (&trimmed[..at], trimmed[at + 1..].trim()),
        None => ("", trimmed.trim()),
    };
    match last.strip_prefix(DECISION_MARKER).map(str::trim) {
        Some(action) if !action.is_empty() => {
            let action: String = action.chars().take(200).collect();
            let body = body.trim();
            let body = if body.is_empty() {
                format!("This needs your decision: {action}")
            } else {
                body.to_owned()
            };
            (body, Some(action))
        }
        _ => (answer.trim().to_owned(), None),
    }
}

/// One question for the owner, attached to its own open item of the asking persona.
struct Question<'a> {
    item_id: String,
    decision_id: String,
    kind: &'a str,
    title: &'a str,
    why: String,
    context: String,
    options: [&'a str; 2],
}

pub(crate) fn ensure_persona(
    tx: &Transaction<'_>,
    persona: Persona,
    now: i64,
) -> Result<(), Error> {
    if domain::get::<PersonaRecord>(tx, "persona", persona.id())?.is_some() {
        return Ok(());
    }
    domain::insert(
        tx,
        "persona",
        persona.id(),
        None,
        &PersonaRecord {
            id: persona.id().into(),
            name: display_name(persona).into(),
            role: persona.policy().contract.into(),
            topic: if persona == Persona::Coordinator {
                "General".into()
            } else {
                display_name(persona).into()
            },
            may: vec![],
            asks_first: vec!["Any action outside the conversation".into()],
        },
        now,
    )
}

fn ask_question(
    tx: &Transaction<'_>,
    dispatch: &Dispatch,
    question: Question<'_>,
    now: i64,
) -> Result<String, Error> {
    let persona = dispatch.persona;
    ensure_persona(tx, persona, now)?;
    let request: String = dispatch.text.chars().take(500).collect();
    domain::insert_item_in(
        tx,
        &WorkItem {
            id: question.item_id.clone(),
            title: question.title.into(),
            kind: Some(question.kind.into()),
            status: "open".into(),
            persona_id: persona.id().into(),
            next_actor: "owner".into(),
            waiting_for: "Your decision".into(),
            why: question.why,
            due_at: None,
            facts: json!({"request": request, "message_id": dispatch.owner_message, "channel": dispatch.via}),
            workflow_id: None,
            created_at: now,
        },
        now,
    )?;
    domain::insert_decision_in(
        tx,
        &Decision {
            id: question.decision_id.clone(),
            item_id: question.item_id,
            persona_id: persona.id().into(),
            kind: "approval".into(),
            title: question.title.into(),
            context: question.context,
            evidence_refs: vec![],
            options: question.options.iter().map(|o| (*o).to_owned()).collect(),
            status: DecisionStatus::Pending,
            answer: None,
            answered_via: None,
            answered_at: None,
            withdrawn_reason: None,
            withdrawn_at: None,
            closed_at: None,
            created_at: now,
        },
        now,
    )?;
    Ok(question.decision_id)
}

/// Records a blocked action as one open item and one pending decision of the asking persona,
/// both keyed by the dispatch so a replay cannot ask twice. Answering it records the answer only.
fn ask_owner(
    tx: &Transaction<'_>,
    dispatch: &Dispatch,
    action: &str,
    now: i64,
) -> Result<String, Error> {
    let request: String = dispatch.text.chars().take(500).collect();
    ask_question(
        tx,
        dispatch,
        Question {
            item_id: format!("ask-item-{}", dispatch.key),
            decision_id: format!("ask-decision-{}", dispatch.key),
            kind: "request",
            title: action,
            why: format!(
                "{} may not do this itself. Approving records your decision; nothing is done automatically.",
                display_name(dispatch.persona)
            ),
            context: format!("You asked: {request}"),
            options: ["Approve", "Not now"],
        },
        now,
    )
}

/// The answer that lets a held tool call run, once.
pub const ALLOW_ONCE: &str = "Allow once";
/// The answer that refuses it; the persona reads the refusal and answers without it.
pub const DENY: &str = "Deny";

/// A permission question waiting for the owner, with the session that waits on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldCall {
    pub decision_id: String,
    pub dispatch: Dispatch,
    pub session: SessionId,
    pub ask: PermissionAsk,
    /// The tools the turn had started calling before it stopped on this request.
    pub tools_before: Vec<String>,
    /// The owner's answer was being passed to the session (see
    /// [`Conversations::begin_answer`]): the call may have run.
    pub answering: bool,
}

/// The tools of `tools` a rerun could repeat, in order, without repeats.
pub fn effectful(tools: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tool in tools {
        if !crate::persona_host::EFFECT_FREE_TOOLS.contains(&tool.as_str()) && !out.contains(tool) {
            out.push(tool.clone());
        }
    }
    out
}

/// Admits the gateway's queued owner instructions to their personas, acknowledging each only
/// after its admission committed. Returns how many were newly admitted.
pub fn admit_telegram(gateway: &TelegramGateway, db: &Path, now: i64) -> anyhow::Result<usize> {
    let mut conversations = Conversations::open(db)?;
    let mut admitted = 0;
    loop {
        let instructions = gateway.instructions(50)?;
        if instructions.is_empty() {
            break;
        }
        for (sequence, instruction) in instructions {
            let target = ReplyTarget::from(&instruction);
            match Persona::conversational(&instruction.persona_id) {
                Some(persona) => {
                    let channel = Channel::Telegram { sequence, target };
                    match conversations.admit(persona, &channel, &instruction.text, now) {
                        Ok(result) => admitted += usize::from(result.new),
                        // Too long or blank: tell the owner rather than dropping it silently.
                        Err(Error::Invalid(_)) => conversations.refuse(
                            sequence,
                            target,
                            "This message was not read: it is empty or longer than 8000 characters.",
                        )?,
                        Err(error) => return Err(error.into()),
                    }
                }
                None => {
                    tracing::warn!(
                        "Telegram instruction from a topic without a conversational persona"
                    );
                    conversations.refuse(
                        sequence,
                        target,
                        "This topic is not mapped to a persona, so nobody read this message. Write in General or in a persona's topic.",
                    )?;
                }
            }
            gateway.acknowledge_instruction(sequence)?;
        }
    }
    Ok(admitted)
}

/// Why the sessions of a previous dispatcher are gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// The process stopped or crashed; this is the next one.
    Restart,
    /// A one-pass run is ending.
    PassEnded,
}

impl Stop {
    /// What the owner should know about waiting questions in this mode.
    fn advice(self) -> &'static str {
        match self {
            Self::Restart => "",
            Self::PassEnded => " A question can stay open only while `assistant serve` runs.",
        }
    }

    fn describe(self) -> &'static str {
        match self {
            Self::Restart => "the assistant restarted",
            Self::PassEnded => "this one-pass run (`assistant tick`) ended",
        }
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// One dispatch pass in a process that does not stay up (`assistant tick`). When nothing is
/// due it still settles what an earlier process left (held calls, turns in flight), without
/// starting any persona; when something is due it answers it, then withdraws any call held in
/// this pass, since its session ends with the process. Does nothing while another process
/// dispatches for this home (`serve`), whose held calls are still live. Returns how many owner
/// messages were answered or given up.
pub async fn run_one_pass(
    dirs: &crate::dirs::AssistantDirs,
    model: Option<String>,
    timeout: Duration,
) -> anyhow::Result<usize> {
    let db = dirs.work_db();
    if Conversations::open(&db)?.due(now_ms(), 1)?.is_empty() {
        let Some(lock) = Dispatcher::lock(&db)? else {
            return Ok(0);
        };
        let settled = Dispatcher::recover(&db, now_ms(), Stop::Restart)?;
        drop(lock);
        return Ok(settled);
    }
    let personas = Arc::new(PersonaHost::start(dirs, model)?);
    let settled = match Dispatcher::open(&db, personas.clone(), timeout)? {
        Some(dispatcher) => {
            let settled = dispatcher.run_once().await;
            let finished = dispatcher.finish();
            settled? + finished?
        }
        None => 0,
    };
    personas.close().await;
    Ok(settled)
}

/// Answers queued owner messages, one at a time. One per `work.db`, across processes.
pub struct Dispatcher {
    _lock: File,
    db: PathBuf,
    host: Arc<PersonaHost>,
    timeout: Duration,
}

impl Dispatcher {
    /// The one dispatcher lock of `db`; `None` while another process holds it.
    fn lock(db: &Path) -> anyhow::Result<Option<File>> {
        let mut lock_path = db.as_os_str().to_os_string();
        lock_path.push(".ask.lock");
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(PathBuf::from(lock_path))?;
        Ok(lock.try_lock().is_ok().then_some(lock))
    }

    /// `None` when another process already dispatches for this database. Opening one first
    /// settles what the previous process left in flight; see [`Self::recover`].
    pub fn open(
        db: &Path,
        host: Arc<PersonaHost>,
        timeout: Duration,
    ) -> anyhow::Result<Option<Self>> {
        let Some(lock) = Self::lock(db)? else {
            return Ok(None);
        };
        Self::recover(db, now_ms(), Stop::Restart)?;
        Ok(Some(Self {
            _lock: lock,
            db: db.to_path_buf(),
            host,
            timeout,
        }))
    }

    /// What a previous process left unfinished, settled without running anything again. A
    /// session cannot outlive its process, so nothing that was waiting or running in one can
    /// be continued:
    ///
    /// - a turn in flight of a persona without effectful tools is queued again (the model is
    ///   asked again; nothing it could do is repeated);
    /// - a turn in flight of a persona with one is ended with a notice that its outcome is
    ///   unknown: a tool may have run, and a rerun could run it twice;
    /// - a held call whose answer had not been passed on did not run: an unanswered question
    ///   is withdrawn, an answered one keeps its answer, and the owner is told the call did not
    ///   run (with any tool the turn used before asking);
    /// - a held call whose answer was being passed on may have run: the owner is told its
    ///   outcome is unknown.
    fn recover(db: &Path, now: i64, stop: Stop) -> anyhow::Result<usize> {
        let mut settled = 0;
        let stopped = stop.describe();
        let advice = stop.advice();
        let mut conversations = Conversations::open(db)?;
        for (held, answer) in conversations.held()? {
            let name = display_name(held.dispatch.persona);
            let tool = &held.ask.tool;
            let before = effectful(&held.tools_before);
            let before = if before.is_empty() {
                String::new()
            } else {
                format!(" Before asking, it had already used {}.", before.join(", "))
            };
            let notice = match (&answer, held.answering) {
                (None, _) => format!(
                    "{name} was waiting for your permission to use {tool} when {stopped}. That call was not run.{before}{advice} Ask again if you still want it."
                ),
                (Some(answer), false) => format!(
                    "You answered \"{answer}\", but {stopped} before passing it on to {name}: the call to {tool} was not run.{before} Ask again if you still want it."
                ),
                (Some(answer), true) if answer.as_str() == DENY => format!(
                    "You answered \"{answer}\": the call to {tool} was refused. The assistant stopped while {name} was continuing, so what it did after that is unknown. It was not repeated.{before}"
                ),
                (Some(answer), true) => format!(
                    "You answered \"{answer}\". The assistant stopped while {name} was continuing, so whether the call to {tool} ran, and what came of it, is unknown. It was not repeated.{before}"
                ),
            };
            let reason = format!(
                "{} before you answered; that call was not run.",
                capitalized(stopped)
            );
            let recorded = conversations.expire_held(&held, &reason, &notice, now)?;
            settled += usize::from(recorded.is_some());
        }
        for (dispatch, effects) in conversations.interrupted()? {
            if effects {
                let recorded = conversations.give_up(
                    &dispatch,
                    &format!(
                        "{} was working on this when the assistant stopped. It may already have used a tool (a search, for example); whether it did is unknown, and it was not repeated. Ask again if you still want it.",
                        display_name(dispatch.persona)
                    ),
                    now,
                )?;
                settled += usize::from(recorded.is_some());
            } else {
                conversations.requeue(&dispatch)?;
            }
        }
        Ok(settled)
    }

    /// Ends a one-pass run (`assistant tick`): its sessions stop with the process, so a call
    /// held in this pass can never be resumed. Each such question is withdrawn now, saying so,
    /// instead of staying open with nothing to answer it.
    pub fn finish(self) -> anyhow::Result<usize> {
        Self::recover(&self.db, now_ms(), Stop::PassEnded)
    }

    /// Resumes the held calls the owner answered, then answers every dispatch due now. A
    /// persona with a call held, including one held earlier in this same pass, keeps its new
    /// messages queued: a message sent into a session waiting on a permission would move it
    /// past that request. Returns how many owner messages were answered or given up.
    pub async fn run_once(&self) -> anyhow::Result<usize> {
        let mut settled = self.resume_answered().await?;
        let mut blocked: std::collections::BTreeSet<&'static str> = Conversations::open(&self.db)?
            .held()?
            .iter()
            .map(|(h, _)| h.dispatch.persona.id())
            .collect();
        let due = Conversations::open(&self.db)?.due(now_ms(), 20)?;
        for dispatch in due {
            if blocked.contains(dispatch.persona.id()) {
                continue;
            }
            let effects = self.host.may_have_effects(dispatch.persona);
            let conversations = Conversations::open(&self.db)?;
            if !conversations.begin_turn(&dispatch, effects)? {
                continue;
            }
            let session = conversations.session(dispatch.persona)?;
            let text = OwnerText::authenticated(dispatch.text.clone());
            let result = self
                .host
                .converse(dispatch.persona, session, &text, self.timeout)
                .await;
            let mut conversations = Conversations::open(&self.db)?;
            let name = display_name(dispatch.persona);
            let recorded = match result {
                Err(HostError::NotStarted(error)) => {
                    // Nothing reached the session: asking again repeats nothing.
                    tracing::warn!(%error, "persona turn did not start");
                    conversations.attempt_failed(&dispatch, now_ms())?
                }
                Ok(reply) => {
                    conversations.set_session(dispatch.persona, reply.session_id)?;
                    let used = effectful(&reply.tools_started);
                    if let Some(ask) = &reply.permission {
                        blocked.insert(dispatch.persona.id());
                        conversations.hold(
                            &dispatch,
                            reply.session_id,
                            ask,
                            &reply.tools_started,
                            now_ms(),
                        )?;
                        // The owner message is not settled yet: it waits for the answer.
                        None
                    } else if reply.outcome == "done" && !reply.text.trim().is_empty() {
                        conversations.answer(&dispatch, &reply.text, now_ms())?
                    } else if used.is_empty() {
                        tracing::warn!(outcome = %reply.outcome, "persona turn ended without an answer");
                        conversations.attempt_failed(&dispatch, now_ms())?
                    } else {
                        conversations.give_up(
                            &dispatch,
                            &format!(
                                "{name} used {} but could not finish its answer. It was not repeated; ask again if you still want it.",
                                used.join(", ")
                            ),
                            now_ms(),
                        )?
                    }
                }
                Err(error) if effects => {
                    // The turn was sent and its end was not seen: a tool may have run.
                    tracing::warn!(%error, "persona turn failed after it started");
                    conversations.give_up(
                        &dispatch,
                        &format!(
                            "{name} did not finish this. Whether it used a tool before stopping is unknown; it was not repeated. Ask again if you still want it."
                        ),
                        now_ms(),
                    )?
                }
                Err(error) => {
                    tracing::warn!(%error, "persona turn failed");
                    conversations.attempt_failed(&dispatch, now_ms())?
                }
            };
            settled += usize::from(recorded.is_some());
        }
        Ok(settled)
    }

    /// Gives the owner's answers to the held calls and records what the resumed turns said.
    async fn resume_answered(&self) -> anyhow::Result<usize> {
        let mut settled = 0;
        for (held, answer) in Conversations::open(&self.db)?.held()? {
            let Some(answer) = answer else { continue };
            if !Conversations::open(&self.db)?.begin_answer(&held)? {
                continue;
            }
            let allow = answer == ALLOW_ONCE;
            let result = self
                .host
                .answer_permission(
                    held.dispatch.persona,
                    held.session,
                    &held.ask,
                    allow,
                    self.timeout,
                )
                .await;
            let mut conversations = Conversations::open(&self.db)?;
            let name = display_name(held.dispatch.persona);
            let tool = &held.ask.tool;
            let refused = "This request is no longer waiting.";
            let recorded = match result {
                Err(HostError::NotStarted(error)) => {
                    tracing::warn!(%error, "held call could not be resumed");
                    conversations.expire_held(
                        &held,
                        refused,
                        &format!(
                            "{name} was no longer waiting for your answer, so the call to {tool} was not run. Ask again if you still want it."
                        ),
                        now_ms(),
                    )?
                }
                Ok(reply) if reply.permission.is_some() => {
                    // The resumed turn stopped on another call: one more question, same message.
                    let next = reply.permission.as_ref().expect("checked");
                    let mut before = held.tools_before.clone();
                    before.extend(reply.tools_started.iter().cloned());
                    let moved = conversations
                        .store
                        .transact(|tx| Conversations::settle_held(tx, &held, now_ms()))?;
                    if moved {
                        conversations.hold(
                            &held.dispatch,
                            held.session,
                            next,
                            &before,
                            now_ms(),
                        )?;
                    }
                    None
                }
                Ok(reply) if reply.outcome == "done" && !reply.text.trim().is_empty() => {
                    conversations.answer_held(&held, &reply.text, now_ms())?
                }
                Ok(reply) => {
                    tracing::warn!(outcome = %reply.outcome, "resumed persona turn ended without an answer");
                    let used = effectful(&reply.tools_started);
                    let used = if used.is_empty() {
                        "It used no further tool.".to_owned()
                    } else {
                        format!("It used {}.", used.join(", "))
                    };
                    conversations.expire_held(
                        &held,
                        refused,
                        &format!(
                            "{name} could not finish after your answer. {used} Nothing was repeated; ask again if you still want it."
                        ),
                        now_ms(),
                    )?
                }
                Err(error) => {
                    // The session took the answer and its end was not seen: never answer twice.
                    tracing::warn!(%error, "resumed persona turn failed");
                    conversations.expire_held(
                        &held,
                        refused,
                        &format!(
                            "{name} did not finish after your answer. Whether the call to {tool} ran is unknown; it was not repeated."
                        ),
                        now_ms(),
                    )?
                }
            };
            settled += usize::from(recorded.is_some());
        }
        Ok(settled)
    }

    /// Answers due dispatches until the task is dropped: when woken, and at least every second.
    pub async fn run(self, wake: Arc<tokio::sync::Notify>) {
        loop {
            if let Err(error) = self.run_once().await {
                tracing::warn!(%error, "dispatch pass failed");
            }
            tokio::select! {
                () = wake.notified() => {}
                () = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests;
