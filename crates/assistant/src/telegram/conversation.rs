//! Talking to a persona: each place has one conversation, and the channel only carries. A message
//! goes to it; what the turn came to is shown, with what it now waits for. The conversation keeps
//! its own question, so a button answers it after a restart too, and nothing written is ever read
//! as an approval.

use std::sync::Arc;

use serde_json::Value;
use tokio::sync::oneshot;
use tokio::task::JoinSet;
use withnav_harness::agent::permissions::PermissionDecision;
use withnav_harness::error::ServerError;
use withnav_harness::session::{Service, SessionId};

use super::place::{Incoming, Place, Said};
use super::{CHUNK, ChannelError, Inner, TURN, Thread, card};
use crate::host::{Asked, HostError};
use crate::persona_host::{OwnerText, PersonaHost, PersonaReply};

/// `perm:<topic, 0 without one>:<request id>:<o|a|r>`: nothing secret, and under Telegram's 64
/// bytes. The button names its topic: Telegram no longer says it for a message of hours ago.
pub(super) const PREFIX: &str = "perm:";

const GONE: &str = "Cette demande n’attend plus (déjà réglée ou remplacée) : rien n’est exécuté.";
const NOT_TAKEN: &str = "Rien n’est exécuté : réessayez, ou répondez sur la page de Bosco.";

/// Why a place's conversation takes no message now.
pub(super) enum Blocked {
    NotRunning,
    Paused,
    Running,
}

/// A place's claim on its running turn, released when the turn's job ends, whatever way.
pub(super) struct Claim {
    inner: Arc<Inner>,
    key: String,
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.inner
            .busy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
    }
}

/// Whether `text` is the `/new` command, alone or addressed to the bot.
fn is_new(text: &str) -> bool {
    let command = text.split_whitespace().next().unwrap_or_default();
    command == "/new" || command.starts_with("/new@")
}

/// Whether the answer found nothing waiting for it, in a conversation that may be gone.
fn no_longer_waits(why: &HostError) -> bool {
    matches!(
        why,
        HostError::Service(
            ServerError::PermissionStale
                | ServerError::SessionNotFound(_)
                | ServerError::SessionArchived { .. }
        )
    )
}

/// What the turn waits for, besides a permission request, as Telegram says it.
fn asked_words(asked: &Asked) -> String {
    match asked {
        Asked::Question { question, options } => {
            // Never numbered: « 2 » would read as a count in the answer.
            let options: String = options
                .iter()
                .map(|option| format!("\n- {option}"))
                .collect();
            let gap = if options.is_empty() { "" } else { "\n" };
            format!("{question}{gap}{options}\n\nRépondez par un message.")
        }
        Asked::Pause => "Le tour s’est arrêté avant la fin. Écrivez pour qu’il continue.".into(),
    }
}

impl Inner {
    fn persona_host(&self) -> Result<PersonaHost, ChannelError> {
        let core = self.host.upgrade().ok_or(ChannelError::Stopped)?;
        Ok(PersonaHost::from_core(core))
    }

    /// The claim on the turn of the place `key`, unless one runs there already.
    pub(super) fn claim(self: &Arc<Self>, key: &str) -> Option<Claim> {
        let claimed = self
            .busy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.to_owned());
        claimed.then(|| Claim {
            inner: Arc::clone(self),
            key: key.to_owned(),
        })
    }

    /// Starts the job that answers `message`: its turn when the place is free, else the
    /// explanation that it is not. The place is claimed here, before the job runs, so two
    /// messages of one batch never run two turns in one conversation.
    pub(super) fn dispatch(
        self: &Arc<Self>,
        message: Incoming,
        update: i64,
        jobs: &mut JoinSet<()>,
    ) {
        let Incoming { place, said, .. } = message;
        let text = match said {
            Said::Text(text) => text,
            Said::Other(item) => return self.dispatch_media(place, item, update, jobs),
        };
        // A sentence written while an album of the place is gathered is its text.
        if !text.starts_with('/')
            && self
                .albums
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .join(&place.key, &text, update)
        {
            return;
        }
        self.received(&[update]);
        let this = Arc::clone(self);
        let Some(claim) = self.claim(&place.key) else {
            jobs.spawn(async move {
                let said = "Not delivered: the previous message in this conversation is still \
                            being worked on. Its answer comes here, or in the web app if it takes \
                            more than 5 minutes. Write again once it has.";
                if let Err(error) = this.send(&place.target, said).await {
                    tracing::warn!(%error, "a Telegram notice was not delivered");
                }
            });
            return;
        };
        jobs.spawn(async move {
            let _claim = claim;
            if let Err(error) = this.take_text(&place, text).await {
                tracing::warn!(%error, "a Telegram message was not answered");
            }
        });
    }

    /// The conversation Telegram continues in `place`. One belongs to the persona that started
    /// it: a topic pointed at another persona since starts afresh.
    fn thread_of(&self, place: &Place) -> Result<Option<SessionId>, ChannelError> {
        Ok(self
            .load()?
            .threads
            .get(&place.key)
            .filter(|thread| thread.persona == place.persona.id())
            .and_then(|thread| thread.session.parse().ok()))
    }

    /// The place's persona service and the conversation Telegram continues there, unless the
    /// conversation takes no message now. One that waits for him takes it: the message answers
    /// its question, or sets aside its permission or secret request.
    pub(super) async fn free(
        &self,
        host: &PersonaHost,
        place: &Place,
    ) -> Result<Result<(Service, Option<SessionId>), Blocked>, ChannelError> {
        let persona = &place.persona;
        // The channel keeps the topics it started with: one may name a persona deleted since,
        // whose service only ends with the process.
        let served = host.roster().persona(persona.id()).is_some();
        let Some(service) = host.service(persona).filter(|_| served) else {
            return Ok(Err(Blocked::NotRunning));
        };
        let thread = self.thread_of(place)?;
        if matches!(host.core().engine.paused_personas(), Ok(paused) if paused.contains(persona.id()))
        {
            return Ok(Err(Blocked::Paused));
        }
        if let Some(id) = thread
            && let Ok(summary) = service.session_summary(id).await
            && summary.actor_state == "running"
        {
            return Ok(Err(Blocked::Running));
        }
        Ok(Ok((service, thread)))
    }

    async fn take_text(self: &Arc<Self>, place: &Place, text: String) -> Result<(), ChannelError> {
        let host = self.persona_host()?;
        let persona = &place.persona;
        // `/new` closes even a conversation that waits or works.
        let served = host.roster().persona(persona.id()).is_some();
        if is_new(&text) && served && host.service(persona).is_some() {
            return self.close_thread(&host, place).await;
        }
        let thread = match self.free(&host, place).await? {
            Ok((_, thread)) => thread,
            Err(blocked) => {
                let why = match blocked {
                    Blocked::NotRunning => "this persona is not running".to_owned(),
                    Blocked::Paused => crate::persona_lifecycle::PAUSED.to_owned(),
                    Blocked::Running => format!(
                        "the {persona} conversation is still working on an earlier turn. Its answer \
                         will be in the web app; write again here once it is done"
                    ),
                };
                return self
                    .send(&place.target, &format!("Not delivered: {why}."))
                    .await;
            }
        };
        let reply = host
            .converse(persona, thread, &OwnerText::authenticated(text), TURN)
            .await;
        self.show(place, reply).await
    }

    /// Closes the place's conversation: the next message starts another.
    async fn close_thread(&self, host: &PersonaHost, place: &Place) -> Result<(), ChannelError> {
        if let Some(service) = host.service(&place.persona)
            && let Some(id) = self.thread_of(place)?
        {
            // Stopped, not deleted: it stays in the web app's history, where it can go on.
            let _ = service.close_session(id).await;
        }
        self.update_state(|state| {
            state.threads.remove(&place.key);
        })?;
        self.send(
            &place.target,
            "Conversation closed. It stays in the web app, where it can continue. Your \
             next message here starts a new one.",
        )
        .await
    }

    /// Records the place's conversation and shows what the turn came to: the persona's answer,
    /// then what it waits for.
    pub(super) async fn show(
        &self,
        place: &Place,
        reply: Result<PersonaReply, HostError>,
    ) -> Result<(), ChannelError> {
        let reply = match reply {
            Ok(reply) => reply,
            Err(HostError::Timeout(_)) => {
                let said = "Toujours en cours : la réponse, et ce qu’elle vous demande s’il y a \
                            lieu, sera sur la page de Bosco.";
                return self.send(&place.target, said).await;
            }
            Err(error) => {
                tracing::warn!(%error, "a Telegram message was not delivered");
                let said = "Not delivered: Bosco could not start the turn.";
                return self.send(&place.target, said).await;
            }
        };
        self.update_state(|state| {
            state.threads.insert(
                place.key.clone(),
                Thread {
                    persona: place.persona.id().to_owned(),
                    session: reply.session_id.to_string(),
                },
            );
        })?;
        // Telegram shows no drawing: he reads it first, as he would see it on the page.
        let zone = self.zone().1;
        let mut said: String = reply
            .drawn
            .iter()
            .map(|drawn| assistant_core::display::answer_text(drawn, zone, CHUNK) + "\n\n")
            .collect();
        said.push_str(&reply.text);
        if let Some(asked) = &reply.asked {
            if !said.is_empty() {
                said.push_str("\n\n");
            }
            said.push_str(&asked_words(asked));
        } else if reply.permission.is_none() && reply.outcome != "done" {
            said.push_str(&format!("\n\n(The turn ended: {}.)", reply.outcome));
        }
        // A turn that only asks says it in the card alone.
        if reply.permission.is_none() || !said.trim().is_empty() {
            self.send(&place.target, &said).await?;
        }
        let Some(ask) = &reply.permission else {
            return Ok(());
        };
        let host = self.persona_host()?;
        let card = card::permission_card(&host, &place.persona, reply.session_id, ask);
        let prefix = format!("{PREFIX}{}:", place.target.topic.unwrap_or(0));
        self.send_message(&card.body(&prefix, &place.target))
            .await
            .map(drop)
    }

    /// His press `<topic>:<request id>:<o|a|r>` under a permission request. The card holds nothing: the
    /// place says which conversation, and the conversation whether it still waits for this one.
    pub(super) async fn press(
        self: &Arc<Self>,
        data: &str,
        query: &str,
        message: &Value,
    ) -> Result<(), ChannelError> {
        let (topic, rest) = data.split_once(':').unwrap_or((data, ""));
        let (request, choice) = rest.rsplit_once(':').unwrap_or((rest, ""));
        let decision = match choice {
            "o" => PermissionDecision::AllowOnce,
            "a" => PermissionDecision::AllowAlways,
            "r" => PermissionDecision::Reject {
                message: Some("The owner declined this.".into()),
            },
            _ => {
                self.answer_callback(query, None).await;
                return Ok(());
            }
        };
        let host = self.persona_host()?;
        let pressed_in = message.pointer("/chat/id").and_then(Value::as_i64);
        let topic = topic.parse().ok().filter(|topic| *topic != 0);
        let waiting = match pressed_in.and_then(|chat| self.place_at(chat, topic)) {
            Some(place) if host.roster().persona(place.persona.id()).is_some() => {
                self.thread_of(&place)?.map(|session| (place, session))
            }
            _ => None,
        };
        let Some((place, session)) = waiting else {
            self.gone(GONE, query, message).await;
            return Ok(());
        };
        // Held for the resumed turn, so a message written meanwhile is told to wait.
        let _claim = self.claim(&place.key);
        let (resolved, took) = oneshot::channel();
        let turn = host.decide(
            &place.persona,
            session,
            request,
            decision.clone(),
            TURN,
            resolved,
        );
        let settle = async {
            let Ok(saved) = took.await else { return };
            let said = match decision {
                PermissionDecision::AllowAlways if saved => "✅ Toujours autorisé.",
                PermissionDecision::AllowAlways => {
                    "✅ Autorisé cette fois seulement : la règle « Toujours » n’a pas pu être \
                     enregistrée."
                }
                PermissionDecision::Reject { .. } => "❌ Refusé.",
                _ => "✅ Autorisé une fois.",
            };
            // Said in passing too: a message of hours ago can no longer be rewritten.
            self.answer_callback(query, Some(said)).await;
            self.settle(message, said).await;
        };
        let (reply, ()) = tokio::join!(turn, settle);
        match reply {
            // The answer was not taken: the call did not run.
            Err(HostError::NotStarted(why)) if no_longer_waits(&why) => {
                self.gone(GONE, query, message).await;
                Ok(())
            }
            Err(HostError::NotStarted(why)) => {
                tracing::warn!(error = %why, "a Telegram permission answer was not taken");
                self.answer_callback(query, Some(NOT_TAKEN)).await;
                Ok(())
            }
            reply => self.show(&place, reply).await,
        }
    }
}
