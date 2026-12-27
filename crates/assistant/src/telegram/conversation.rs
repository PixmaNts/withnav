//! Talking to a persona: each place has one conversation. A message goes to it; what the
//! conversation says is shown by one follower, in order, whoever asked for the turn, from the
//! event after the last one shown. The conversation keeps its own question, so a button answers it
//! after a restart too, and nothing written is ever read as an approval.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::task::JoinSet;
use withnav_harness::agent::permissions::PermissionDecision;
use withnav_harness::bus::command::ContentBlock;
use withnav_harness::bus::event::EventEnvelope;
use withnav_harness::error::ServerError;
use withnav_harness::session::{CaptainAnswer, Service, SessionId};

use super::place::{Incoming, Place, Said};
use super::{CHUNK, ChannelError, Inner, MAX_RETRY_WAIT, Thread, card};
use crate::host::PermissionAsk;
use crate::persona_host::{OwnerText, PersonaHost, say};

/// `perm:<topic, 0 without one>:<request id>:<o|a|r>`: nothing secret, and under Telegram's 64
/// bytes. The button names its topic: Telegram no longer says it for a message of hours ago.
pub(super) const PREFIX: &str = "perm:";

/// How often the conversations are read for something new to show.
const FOLLOW: Duration = Duration::from_secs(1);

const GONE: &str = "Cette demande n’attend plus (déjà réglée ou remplacée) : rien n’est exécuté.";
const STARTED: &str = "Cette demande n’attend plus : la relecture automatique l’a déjà autorisée.";
const NOT_TAKEN: &str = "Rien n’est exécuté : réessayez, ou répondez sur la page de Bosco.";
pub(super) const NOT_STARTED: &str = "Pas reçu : Bosco n’a pas pu démarrer le tour.";

/// Why a place's conversation takes no message now.
pub(super) enum Blocked {
    NotRunning,
    Paused,
}

impl Blocked {
    pub(super) fn said(&self) -> &'static str {
        match self {
            Self::NotRunning => "Pas reçu : ce persona ne tourne pas.",
            Self::Paused => {
                "Pas reçu : ce persona est en pause. Reprenez-le dans « Personas », puis renvoyez."
            }
        }
    }
}

/// What one event of a conversation says on Telegram.
enum Line {
    Text(String),
    /// A permission card's `sendMessage` body.
    Card(Value),
}

/// Whether `text` is the `/new` command, alone or addressed to the bot.
fn is_new(text: &str) -> bool {
    let command = text.split_whitespace().next().unwrap_or_default();
    command == "/new" || command.starts_with("/new@")
}

/// Whether the answer found nothing waiting for it, in a conversation that may be gone.
fn no_longer_waits(why: &ServerError) -> bool {
    matches!(
        why,
        ServerError::PermissionStale
            | ServerError::SessionNotFound(_)
            | ServerError::SessionArchived { .. }
    )
}

/// An `agent.yield` as Telegram says it: only a question or a secret request names the call that
/// waits. `secret_at` says where a secret is asked for.
fn yield_words(payload: &Value, secret_at: impl FnOnce() -> String) -> String {
    if payload["question_call_id"].is_null() {
        return "Le tour s’est arrêté avant la fin. Écrivez pour qu’il continue.".into();
    }
    if payload["kind"] == "secret" {
        let at = secret_at();
        return format!("Une demande de secret vous attend {at}\nNe l’envoyez pas ici.");
    }
    let mut said = payload["question"].as_str().unwrap_or_default().to_owned();
    let options = payload["choices"]["options"].as_array();
    for (index, option) in options.into_iter().flatten().enumerate() {
        // Never numbered: « 2 » would read as a count in the answer.
        said.push_str(if index == 0 { "\n\n- " } else { "\n- " });
        said.push_str(option["label"].as_str().unwrap_or_default());
        if let Some(description) = option["description"].as_str() {
            said.push_str(" : ");
            said.push_str(description);
        }
    }
    said.push_str("\n\nRépondez par un message.");
    said
}

/// Gives the conversation his answer to `request`. Once it took effect, whether an Always rule
/// was saved; `None` when the automatic review had already let the call start.
async fn answer(
    service: &Service,
    session: SessionId,
    request: &str,
    decision: PermissionDecision,
) -> Result<Option<bool>, ServerError> {
    let request = request
        .parse::<ulid::Ulid>()
        .map_err(|_| ServerError::PermissionStale)?;
    // Before subscribing: a conversation that no longer runs is resumed first.
    service.answering_handle(session).await?;
    let subscription = service.subscribe(session, None).await?;
    let mut live = subscription.live.ok_or(ServerError::SessionStopping)?;
    let decision = CaptainAnswer::Decide(decision);
    let taken = service
        .answer_permission_bound(session, request, decision, None, None)
        .await?;
    if taken == withnav_harness::session::AnswerOutcome::AlreadyStarted {
        return Ok(None);
    }
    while let Some(event) = live.recv().await {
        if event.kind == "permission.resolved" && event.payload["request_id"] == request.to_string()
        {
            return Ok(Some(event.payload["always_saved"] == true));
        }
    }
    Err(ServerError::SessionStopping)
}

impl Inner {
    pub(super) fn persona_host(&self) -> Result<PersonaHost, ChannelError> {
        let core = self.host.upgrade().ok_or(ChannelError::Stopped)?;
        Ok(PersonaHost::from_core(core))
    }

    /// Sends `message` to its place's conversation. A text is sent before the next update is
    /// read, so two keep their order; what is not text goes on beside the polling.
    pub(super) async fn dispatch(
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
        // A task of its own: a stop gives up the read, never a message already taken.
        let sent = tokio::spawn(async move { this.take_text(&place, text).await });
        if let Ok(Err(error)) = sent.await {
            tracing::warn!(%error, "a Telegram message was not answered");
        }
    }

    /// The conversation Telegram follows in `place`, and the last event shown. One belongs to the
    /// persona that started it: a topic pointed at another persona since starts afresh.
    pub(super) fn thread_of(
        &self,
        place: &Place,
    ) -> Result<Option<(SessionId, u64)>, ChannelError> {
        Ok(self
            .load()?
            .followed
            .get(&place.key)
            .filter(|thread| thread.persona == place.persona.id())
            .and_then(|thread| Some((thread.session.parse().ok()?, thread.shown))))
    }

    /// The place's persona service, unless its conversation takes no message now.
    pub(super) fn free(&self, host: &PersonaHost, place: &Place) -> Result<Service, Blocked> {
        let persona = &place.persona;
        // The channel keeps the topics it started with: one may name a persona deleted since,
        // whose service only ends with the process.
        let served = host.roster().persona(persona.id()).is_some();
        let Some(service) = host.service(persona).filter(|_| served) else {
            return Err(Blocked::NotRunning);
        };
        if matches!(host.core().engine.paused_personas(), Ok(paused) if paused.contains(persona.id()))
        {
            return Err(Blocked::Paused);
        }
        Ok(service)
    }

    /// The place's conversation, continued or opened, and followed from now on; `None` when it
    /// cannot be opened. One at a time, so two messages never open two.
    pub(super) async fn conversation(
        &self,
        host: &PersonaHost,
        place: &Place,
    ) -> Result<Option<SessionId>, ChannelError> {
        let _one = self.opening.lock().await;
        let former = self.thread_of(place)?.map(|(session, _)| session);
        let session = match host.open_conversation(&place.persona, former).await {
            Ok(session) => session,
            Err(error) => {
                tracing::warn!(%error, "a Telegram conversation was not opened");
                return Ok(None);
            }
        };
        if former != Some(session) {
            let thread = Thread {
                persona: place.persona.id().to_owned(),
                session: session.to_string(),
                shown: 0,
            };
            self.update_state(|state| state.followed.insert(place.key.clone(), thread))?;
        }
        Ok(Some(session))
    }

    async fn take_text(&self, place: &Place, text: String) -> Result<(), ChannelError> {
        let host = self.persona_host()?;
        let persona = &place.persona;
        // `/new` closes even a conversation that waits or works.
        let served = host.roster().persona(persona.id()).is_some();
        if is_new(&text) && served && host.service(persona).is_some() {
            return self.close_thread(&host, place).await;
        }
        let service = match self.free(&host, place) {
            Ok(service) => service,
            Err(blocked) => return self.send(&place.target, blocked.said()).await,
        };
        let Some(session) = self.conversation(&host, place).await? else {
            return self.send(&place.target, NOT_STARTED).await;
        };
        let text = OwnerText::authenticated(text).as_str().to_owned();
        let content = vec![ContentBlock::Text { text }];
        if let Err(error) = say(&service, session, content).await {
            tracing::warn!(%error, "a Telegram message was not delivered");
            return self.send(&place.target, NOT_STARTED).await;
        }
        Ok(())
    }

    /// Closes the place's conversation: the next message starts another.
    async fn close_thread(&self, host: &PersonaHost, place: &Place) -> Result<(), ChannelError> {
        let thread = self.thread_of(place)?;
        // Forgotten first: how the closing ends its turn is not news.
        self.update_state(|state| {
            state.followed.remove(&place.key);
        })?;
        if let Some(service) = host.service(&place.persona)
            && let Some((session, _)) = thread
        {
            // Stopped, not deleted: it stays in the web app's history, where it can go on.
            let _ = service.close_session(session).await;
        }
        self.send(
            &place.target,
            "Conversation closed. It stays in the web app, where it can continue. Your \
             next message here starts a new one.",
        )
        .await
    }

    /// [`Self::follow_all`] until the host stops or `stop` says true, heeded between two passes.
    pub(super) async fn follow_until(&self, mut stop: tokio::sync::watch::Receiver<bool>) {
        while self.host.strong_count() > 0 {
            let pause = self.follow_all().await;
            tokio::select! {
                biased;
                _ = stop.wait_for(|stop| *stop) => return,
                () = tokio::time::sleep(pause) => {}
            }
        }
    }

    /// Shows in each place what its conversation said since the last event shown, and says how
    /// long to wait before looking again.
    pub(super) async fn follow_all(&self) -> Duration {
        let Ok(host) = self.persona_host() else {
            return FOLLOW;
        };
        let mut pause = FOLLOW;
        for place in self.places() {
            if let Err(error) = self.follow(&host, &place).await {
                pause = pause.max(match error {
                    ChannelError::RateLimited(wait) => wait.min(MAX_RETRY_WAIT),
                    _ => self.retry,
                });
                tracing::warn!(%error, "a conversation was not shown on Telegram");
            }
        }
        pause
    }

    /// Each event is marked shown just before it leaves, and the mark taken back only when
    /// nothing left: what may have reached him is never sent again.
    async fn follow(&self, host: &PersonaHost, place: &Place) -> Result<(), ChannelError> {
        let Some((session, shown)) = self.thread_of(place)? else {
            return Ok(());
        };
        let Some(service) = host.service(&place.persona) else {
            return Ok(());
        };
        let events = service.events_after(session, Some(shown)).await?;
        for (at, event) in events.iter().enumerate() {
            let Some(line) = self.line(host, place, session, event, &events[at + 1..]) else {
                continue;
            };
            let Some(before) = self.mark_shown(place, session, event.seq)? else {
                return Ok(());
            };
            let sent = match line {
                Line::Text(text) => self.send(&place.target, &text).await,
                Line::Card(body) => self.send_message(&body).await.map(drop),
            };
            if matches!(
                sent,
                Err(ChannelError::Unreachable(_) | ChannelError::RateLimited(_))
            ) {
                self.mark_shown(place, session, before)?;
            }
            sent?;
        }
        if let Some(last) = events.last() {
            self.mark_shown(place, session, last.seq)?;
        }
        Ok(())
    }

    /// Records `seq` as the last event shown of the place's conversation `session`, and returns
    /// the former one; `None` when the place follows another since.
    fn mark_shown(
        &self,
        place: &Place,
        session: SessionId,
        seq: u64,
    ) -> Result<Option<u64>, ChannelError> {
        let session = session.to_string();
        self.update_state(|state| {
            let thread = state.followed.get_mut(&place.key)?;
            (thread.session == session).then(|| std::mem::replace(&mut thread.shown, seq))
        })
    }

    /// What `event` says, `None` for one that says nothing on Telegram.
    fn line(
        &self,
        host: &PersonaHost,
        place: &Place,
        session: SessionId,
        event: &EventEnvelope,
        later: &[EventEnvelope],
    ) -> Option<Line> {
        let payload = &event.payload;
        match event.kind.as_str() {
            "llm.response" => payload["message"]["text"]
                .as_str()
                .filter(|text| !text.trim().is_empty())
                .map(|text| Line::Text(text.to_owned())),
            // Telegram shows no drawing: he reads it, as he would see it on the page.
            "tool.post_call" => {
                let drawn = payload["metadata"][crate::displays::tool::DISPLAY].clone();
                let drawn = serde_json::from_value(drawn).ok()?;
                let text = assistant_core::display::answer_text(&drawn, self.zone().1, CHUNK);
                Some(Line::Text(text))
            }
            "permission.requested" if payload["child_session_id"].is_null() => {
                // Answered since: there is nothing left to press.
                let resolved = later.iter().any(|event| {
                    event.kind == "permission.resolved"
                        && event.payload["request_id"] == payload["request_id"]
                });
                let ask = PermissionAsk::read(payload).filter(|_| !resolved)?;
                let card = card::permission_card(host, &place.persona, session, &ask);
                let prefix = format!("{PREFIX}{}:", place.target.topic.unwrap_or(0));
                Some(Line::Card(card.body(&prefix, &place.target)))
            }
            "agent.yield" => Some(Line::Text(yield_words(payload, || {
                let persona = place.persona.id();
                match &self.config.web_url {
                    Some(base) => format!("ici : {base}/#conversation/{persona}/{session}"),
                    None => format!(
                        "dans la conversation de {}, dans l’interface web.",
                        host.roster().shown_name(persona)
                    ),
                }
            }))),
            "turn.end" => match payload["outcome"].as_str().unwrap_or("unknown") {
                "done" | "yielded" => None,
                outcome => Some(Line::Text(format!("(The turn ended: {outcome}.)"))),
            },
            _ => None,
        }
    }

    /// Waits until no followed conversation has a turn running or to run, for
    /// [`super::TelegramChannel::poll_once`].
    pub(super) async fn at_rest(&self) {
        let Ok(host) = self.persona_host() else {
            return;
        };
        for place in self.places() {
            while let Ok(Some((session, _))) = self.thread_of(&place)
                && let Some(service) = host.service(&place.persona)
                && let Ok(handle) = service.routable_handle(session).await
                && let Ok(events) = service.events_after(session, None).await
                && (handle.status.has_queued_captain()
                    || handle.actor_state() == "running"
                    || events
                        .iter()
                        .rev()
                        .find_map(|event| match event.kind.as_str() {
                            "turn.end" => Some(false),
                            "message.received" | "permission.resolved" | "turn.start" => Some(true),
                            _ => None,
                        })
                        == Some(true))
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }

    /// His press `<topic>:<request id>:<o|a|r>` under a permission request. The card holds nothing: the
    /// place says which conversation, and the conversation whether it still waits for this one.
    pub(super) async fn press(
        &self,
        data: &str,
        query: &str,
        message: &Value,
    ) -> Result<(), ChannelError> {
        let (topic, rest) = data.split_once(':').unwrap_or((data, ""));
        let (request, choice) = rest.rsplit_once(':').unwrap_or((rest, ""));
        let decision = match choice {
            "o" => PermissionDecision::AllowOnce,
            "a" => PermissionDecision::AllowAlways,
            _ => PermissionDecision::Reject {
                message: Some("The owner declined this.".into()),
            },
        };
        let host = self.persona_host()?;
        let pressed_in = message.pointer("/chat/id").and_then(Value::as_i64);
        let topic = topic.parse().ok().filter(|topic| *topic != 0);
        let waiting = match pressed_in.and_then(|chat| self.place_at(chat, topic)) {
            Some(place) if host.roster().persona(place.persona.id()).is_some() => {
                self.thread_of(&place)?.zip(host.service(&place.persona))
            }
            _ => None,
        };
        let Some(((session, _), service)) = waiting else {
            self.gone(GONE, query, message).await;
            return Ok(());
        };
        let said = match answer(&service, session, request, decision.clone()).await {
            Ok(Some(saved)) => match decision {
                PermissionDecision::AllowAlways if saved => "✅ Toujours autorisé.",
                PermissionDecision::AllowAlways => {
                    "✅ Autorisé cette fois seulement : la règle « Toujours » n’a pas pu être \
                     enregistrée."
                }
                PermissionDecision::Reject { .. } => "❌ Refusé.",
                _ => "✅ Autorisé une fois.",
            },
            Ok(None) => {
                self.gone(STARTED, query, message).await;
                return Ok(());
            }
            // The answer was not taken: the call did not run.
            Err(why) if no_longer_waits(&why) => {
                self.gone(GONE, query, message).await;
                return Ok(());
            }
            Err(why) => {
                tracing::warn!(error = %why, "a Telegram permission answer was not taken");
                self.answer_callback(query, Some(NOT_TAKEN)).await;
                return Ok(());
            }
        };
        // Said in passing too: a message of hours ago can no longer be rewritten.
        self.answer_callback(query, Some(said)).await;
        self.settle(message, said).await;
        Ok(())
    }
}
