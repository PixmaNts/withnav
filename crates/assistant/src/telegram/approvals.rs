//! A persona's permission request, answered by buttons: the card says the whole call, and a press
//! by the owner, in the card's own place, answers that very request once. What cannot be read
//! whole on the card can only be refused from here. Nothing written is ever read as an answer.
//!
//! The questions of an outside agent use the same cards, in the owner's private chat: the page
//! may answer them too, and the card is then rewritten with what became of it.
//!
//! The cards are kept in memory: after a restart, a press finds none and nothing runs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use assistant_api::web::{AgentAsk, AgentAskPart};
use assistant_core::{confinement, display};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use withnav_harness::agent::permissions::PermissionDecision;
use withnav_harness::permission::decisions;
use withnav_harness::permission::floor::{self, FloorContext};
use withnav_harness::session::SessionId;

use super::{CHUNK, ChannelError, Claim, Inner, Place, TURN, Target, deadline_text};
use crate::agent_asks::{Asks, Untold, part};
use crate::host::{HostError, PermissionAsk};
use crate::persona_host::PersonaHost;
use crate::personas::Persona;

/// The place of an agent's question is its own, so several can wait at once beside a persona's.
const AGENT_KEY: &str = "agent:";

/// `perm:<request id>:<o|a|r>`, 33 bytes: nothing secret, and under Telegram's 64.
pub(super) const PREFIX: &str = "perm:";

pub(super) const STILL_WAITING: &str = "Pas reçu : la conversation attend votre réponse à une \
    demande d’autorisation ou à une question. Répondez par les boutons de la demande ou sur la \
    page de Bosco, puis réécrivez. Un message écrit ne répond à rien.";
const GONE: &str = "Cette demande n’attend plus (déjà réglée, remplacée, ou Bosco a redémarré) : \
    rien n’est exécuté.";
const NOT_YET: &str = "La demande n’est pas encore prête : réessayez.";
const NOT_HERE: &str = "Ce bouton ne répond pas à cette demande : rien n’est exécuté.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Choice {
    Once,
    Always,
    Refuse,
}

/// What he pressed, with what answering the press needs.
pub(super) struct Press {
    pub choice: Choice,
    query: String,
    message: Value,
    /// The channel that received the press: the one that sent the card may have been replaced.
    channel: Arc<Inner>,
    /// Dropped once the press is dealt with, which the job that received it waits for.
    _done: oneshot::Sender<()>,
}

/// A request as his phone shows it.
pub(super) struct Card {
    /// The request's id, which the buttons carry.
    pub id: String,
    pub text: String,
    /// The parts that come from the call, in UTF-16 units: drawn as `pre` blocks, which keep
    /// every space and which no line of Bosco's can be taken for.
    blocks: Vec<(usize, usize)>,
    /// The whole call is in `text`: it may be allowed from here.
    approving: bool,
    always: bool,
}

/// One card whose buttons wait.
pub(super) struct Open {
    key: String,
    /// Whose request it is, and the owner and bot it was put to.
    persona: Persona,
    owner: i64,
    bot: String,
    target: Target,
    message: Option<i64>,
    approving: bool,
    always: bool,
    answer: oneshot::Sender<Press>,
}

pub(super) type Cards = Arc<Mutex<HashMap<String, Open>>>;

impl Inner {
    /// The bot the token is for: the digits before `:`, never the secret.
    fn bot(&self) -> String {
        self.token.split(':').next().unwrap_or_default().to_owned()
    }

    /// Whether the settings still give the card's place to the persona that asked, with the
    /// same owner and bot.
    fn still_placed(&self, open: &Open) -> bool {
        let forum = self.config.forum.as_ref().map(|forum| forum.chat_id);
        let chat = Some(open.target.chat_id);
        let persona = match open.target.topic {
            Some(topic) if chat == forum => self.topics.get(&topic),
            None if (open.key == super::PRIVATE || open.key.starts_with(AGENT_KEY))
                && chat == self.config.private_chat =>
            {
                Some(&Persona::Coordinator)
            }
            None if open.key == super::GENERAL && chat == forum => Some(&Persona::Coordinator),
            _ => None,
        };
        persona == Some(&open.persona)
            && open.owner == self.config.owner_user_id
            && open.bot == self.bot()
    }

    pub(super) fn drop_moved_cards(&self) {
        let mut cards = self.cards.lock().unwrap_or_else(|e| e.into_inner());
        cards.retain(|_, open| self.still_placed(open));
    }

    /// Puts `card` in `place` and yields what he presses there: the owner only, once. The
    /// receiver closes without a press when a later card of the place replaces this one. It
    /// takes the place of the card waiting there.
    async fn ask_owner(
        &self,
        place: &Place,
        card: Card,
    ) -> Result<oneshot::Receiver<Press>, ChannelError> {
        let (answer, pressed) = oneshot::channel();
        let button = |text: &str, choice: &str| json!({"text": text, "callback_data": format!("{PREFIX}{}:{choice}", card.id)});
        let mut row = Vec::new();
        if card.approving {
            row.push(button("Autoriser une fois", "o"));
            if card.always {
                row.push(button("Toujours", "a"));
            }
        }
        row.push(button("Refuser", "r"));
        let mut body = json!({
            "chat_id": place.target.chat_id,
            "text": card.text,
            "reply_markup": {"inline_keyboard": [row]},
            "link_preview_options": {"is_disabled": true},
        });
        if !card.blocks.is_empty() {
            body["entities"] = card
                .blocks
                .iter()
                .map(|(offset, length)| json!({"type": "pre", "offset": offset, "length": length}))
                .collect();
        }
        if let Some(topic) = place.target.topic {
            body["message_thread_id"] = json!(topic);
        }
        let open = |cards: &mut HashMap<String, Open>| {
            cards.retain(|_, open| open.key != place.key);
            cards.insert(
                card.id.clone(),
                Open {
                    key: place.key.clone(),
                    persona: place.persona.clone(),
                    owner: self.config.owner_user_id,
                    bot: self.bot(),
                    target: place.target,
                    message: None,
                    approving: card.approving,
                    always: card.always,
                    answer,
                },
            );
        };
        // Known before it is shown: a press may come before the send returns.
        open(&mut self.cards.lock().unwrap_or_else(|e| e.into_inner()));
        let sent = self.send_ask(&body).await;
        let mut cards = self.cards.lock().unwrap_or_else(|e| e.into_inner());
        match sent {
            Ok(sent) => {
                if let Some(open) = cards.get_mut(&card.id) {
                    open.message = sent["message_id"].as_i64();
                }
                Ok(pressed)
            }
            Err(error) => {
                cards.remove(&card.id);
                Err(error)
            }
        }
    }

    /// The owner's press `<request id>:<choice>` on `message`. Only a button the card holds,
    /// pressed on that card, takes it; the first one does.
    pub(super) async fn press(self: &Arc<Self>, data: &str, query: &str, message: &Value) {
        let (id, choice) = data.rsplit_once(':').unwrap_or((data, ""));
        let taken = {
            let mut cards = self.cards.lock().unwrap_or_else(|e| e.into_inner());
            // Settings saved since may have given the place away, under a card put meanwhile.
            cards.retain(|_, open| self.still_placed(open));
            let fits = cards.get(id).map(|open| {
                let topic = (message["is_topic_message"] == true)
                    .then(|| message["message_thread_id"].as_i64())
                    .flatten();
                let here = message.pointer("/chat/id").and_then(Value::as_i64)
                    == Some(open.target.chat_id)
                    && topic == open.target.topic;
                // Until the send returns, nothing says which message the card is.
                let Some(sent) = open.message else {
                    return Err(if here { NOT_YET } else { NOT_HERE });
                };
                let here = here && message["message_id"].as_i64() == Some(sent);
                match choice {
                    "o" if here && open.approving => Ok(Choice::Once),
                    "a" if here && open.approving && open.always => Ok(Choice::Always),
                    "r" if here => Ok(Choice::Refuse),
                    _ => Err(NOT_HERE),
                }
            });
            match fits {
                Some(Ok(choice)) => Ok(cards.remove(id).map(|open| (open, choice))),
                Some(Err(why)) => Err(why),
                None => Ok(None),
            }
        };
        match taken {
            Ok(Some((open, choice))) => {
                let (done, dealt) = oneshot::channel();
                let press = Press {
                    choice,
                    query: query.to_owned(),
                    message: message.clone(),
                    channel: Arc::clone(self),
                    _done: done,
                };
                // Nothing waits for it any more: as for a card that is gone.
                match open.answer.send(press) {
                    Ok(()) => {
                        let _ = dealt.await;
                    }
                    Err(_) => self.gone(query, message).await,
                }
            }
            Ok(None) => self.gone(query, message).await,
            Err(why) => self.answer_callback(query, Some(why)).await,
        }
    }

    async fn gone(&self, query: &str, message: &Value) {
        self.answer_callback(query, Some(GONE)).await;
        self.clear_keyboard(message).await;
    }

    /// Puts the request a turn of `place` stopped on before him. His press resumes the turn,
    /// whose next request gets a card in its turn.
    pub(super) async fn put_permission(
        &self,
        place: &Place,
        session: SessionId,
        ask: PermissionAsk,
    ) -> Result<(), ChannelError> {
        let pressed = self.put_card(place, session, &ask).await?;
        let place = place.clone();
        tokio::spawn(async move {
            let mut waiting = Some((session, ask, pressed));
            while let Some((session, ask, pressed)) = waiting.take() {
                let Ok(press) = pressed.await else { return };
                let channel = Arc::clone(&press.channel);
                let next = async {
                    let Some((session, ask)) =
                        channel.resume(&place, session, &ask, &press).await?
                    else {
                        return Ok(None);
                    };
                    let pressed = channel.put_card(&place, session, &ask).await?;
                    Ok::<_, ChannelError>(Some((session, ask, pressed)))
                };
                match next.await {
                    Ok(next) => waiting = next,
                    Err(error) => {
                        tracing::warn!(%error, "a Telegram permission answer was not delivered");
                    }
                }
            }
        });
        Ok(())
    }

    async fn put_card(
        &self,
        place: &Place,
        session: SessionId,
        ask: &PermissionAsk,
    ) -> Result<oneshot::Receiver<Press>, ChannelError> {
        let host = PersonaHost::from_core(self.host.upgrade().ok_or(ChannelError::Stopped)?);
        let card = permission_card(&host, &place.persona, session, ask);
        self.ask_owner(place, card).await
    }

    /// Answers `ask` as `press` says, if the place's conversation still waits on it, sends what
    /// the resumed turn says and yields the request it stopped on in turn.
    async fn resume(
        self: &Arc<Self>,
        place: &Place,
        session: SessionId,
        ask: &PermissionAsk,
        press: &Press,
    ) -> Result<Option<(SessionId, PermissionAsk)>, ChannelError> {
        let host = PersonaHost::from_core(self.host.upgrade().ok_or(ChannelError::Stopped)?);
        let persona = &place.persona;
        let current = self.load()?.threads.get(&place.key).is_some_and(|thread| {
            thread.persona == persona.id() && thread.session == session.to_string()
        });
        let mut waits = false;
        if current
            && let Some(service) = host.service(persona)
            && let Ok(handle) = service.routable_handle(session).await
        {
            waits = handle
                .status
                .waiting_request()
                .is_some_and(|waiting| waiting.request_id.to_string() == ask.request_id);
        }
        if !waits {
            self.gone(&press.query, &press.message).await;
            return Ok(None);
        }
        let claimed = self
            .busy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(place.key.clone());
        let _claim = claimed.then(|| Claim {
            inner: Arc::clone(self),
            key: place.key.clone(),
        });
        let decision = match press.choice {
            Choice::Once => PermissionDecision::AllowOnce,
            Choice::Always => PermissionDecision::AllowAlways,
            Choice::Refuse => PermissionDecision::Reject {
                message: Some("The owner declined this.".into()),
            },
        };
        let (resolved, took) = oneshot::channel();
        let turn = host.decide(persona, session, ask, decision, TURN, resolved);
        let settle = async {
            let Ok(saved) = took.await else { return };
            let said = match press.choice {
                Choice::Once => "✅ Autorisé une fois.",
                Choice::Always if saved => "✅ Toujours autorisé.",
                Choice::Always => {
                    "✅ Autorisé cette fois seulement : la règle « Toujours » n’a pas pu être \
                     enregistrée."
                }
                Choice::Refuse => "❌ Refusé.",
            };
            self.answer_callback(&press.query, None).await;
            self.settle(&press.message, said).await;
        };
        let (reply, ()) = tokio::join!(turn, settle);
        if matches!(reply, Err(HostError::NotStarted(_))) {
            self.gone(&press.query, &press.message).await;
            return Ok(None);
        }
        self.deliver(place, reply).await
    }

    /// Writes what was decided under the card and removes its buttons; best effort.
    async fn settle(&self, message: &Value, said: &str) {
        let (Some(chat), Some(id), Some(text)) = (
            message.pointer("/chat/id").and_then(Value::as_i64),
            message["message_id"].as_i64(),
            message["text"].as_str(),
        ) else {
            return self.clear_keyboard(message).await;
        };
        let mut body = json!({
            "chat_id": chat,
            "message_id": id,
            "text": format!("{text}\n\n{said}"),
            "reply_markup": {"inline_keyboard": []},
            "link_preview_options": {"is_disabled": true},
        });
        if message["entities"].is_array() {
            body["entities"] = message["entities"].clone();
        }
        if let Err(error) = self.call("editMessageText", &body).await {
            tracing::warn!(%error, "a permission card was not rewritten");
            self.clear_keyboard(message).await;
        }
    }

    /// Puts before him the agents' questions not sent yet. Without a private chat they wait on
    /// the page alone, and a failure here changes nothing for the work.
    pub(super) async fn send_agent_asks(self: &Arc<Self>) {
        let (Some(chat), Some(host)) = (self.config.private_chat, self.host.upgrade()) else {
            return;
        };
        let zone = self.zone();
        for untold in host.agent_runs.asks.take_untold() {
            let place = Place {
                key: format!("{AGENT_KEY}{}", untold.ask.id),
                persona: Persona::Coordinator,
                target: Target {
                    chat_id: chat,
                    topic: None,
                },
            };
            let card = agent_card(&untold, &deadline_text(&untold.ask.expires_at, zone));
            let (text, blocks) = (card.text.clone(), card.blocks.clone());
            let id = card.id.clone();
            match self.ask_owner(&place, card).await {
                Ok(pressed) => {
                    let sent = self
                        .cards
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&id)
                        .and_then(|open| open.message);
                    let message = sent.map(|sent| {
                        let entities: Vec<Value> = blocks
                            .iter()
                            .map(|(offset, length)| json!({"type": "pre", "offset": offset, "length": length}))
                            .collect();
                        json!({"message_id": sent, "chat": {"id": chat}, "text": text,
                               "entities": entities})
                    });
                    let asks = Arc::clone(&host.agent_runs.asks);
                    tokio::spawn(Arc::clone(self).follow_agent_ask(asks, untold, pressed, message));
                }
                Err(error) => {
                    tracing::warn!(%error, "an agent's question was not sent to Telegram");
                    let asks = Arc::clone(&host.agent_runs.asks);
                    // A refusal would repeat. What never left is tried again; a card that may
                    // have arrived, a few times only.
                    let pause = match error {
                        ChannelError::Unreachable(_) => Some(self.retry),
                        ChannelError::RateLimited(wait) => Some(wait.max(self.retry)),
                        ChannelError::Request(_) => asks.lost(&id).then_some(self.retry),
                        _ => None,
                    };
                    if let Some(pause) = pause {
                        tokio::spawn(async move {
                            tokio::time::sleep(pause).await;
                            asks.send_again(&id);
                        });
                    }
                }
            }
        }
    }

    /// Takes his press on an agent's card, or rewrites the card once the question is settled
    /// without one: on the page, by its deadline, or withdrawn.
    async fn follow_agent_ask(
        self: Arc<Self>,
        asks: Arc<Asks>,
        untold: Untold,
        mut pressed: oneshot::Receiver<Press>,
        message: Option<Value>,
    ) {
        let mut settled = untold.settled;
        let press = tokio::select! {
            biased;
            press = &mut pressed => press.ok(),
            how = async { settled.wait_for(Option::is_some).await.ok().and_then(|how| *how) } => {
                let taken = self
                    .cards
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&untold.ask.id)
                    .is_none();
                if taken {
                    // A press took the card first: it is answered below.
                    pressed.await.ok()
                } else {
                    if let (Some(message), Some(how)) = (message, how) {
                        self.settle(&message, how.words()).await;
                    }
                    return;
                }
            }
        };
        // The card was dropped unanswered: the settings moved its place. Another is sent
        // while the question waits.
        let Some(press) = press else {
            return asks.send_again(&untold.ask.id);
        };
        let allow = press.choice == Choice::Once;
        let said = match asks.answer(&untold.ask.id, &untold.ask.task_id, allow) {
            Ok(how) => how.words().to_owned(),
            Err(refused) => refused.words(),
        };
        let channel = Arc::clone(&press.channel);
        channel.answer_callback(&press.query, Some(&said)).await;
        channel.settle(&press.message, &said).await;
    }
}

/// The agent's own words on one line, credentials hidden and hidden characters written out.
pub(crate) fn shown_line(text: &str) -> String {
    let mut written = Written::default();
    written.push(
        &decisions::redact_text(text).replace(['\n', '\t'], " "),
        true,
    );
    written.text
}

/// An agent's call as the owner reads it, on the page and on his phone.
pub(crate) struct Shown {
    pub parts: Vec<AgentAskPart>,
    /// Something that reads as a credential is hidden.
    pub masked: bool,
    /// Hidden or misleading characters are written out.
    pub misleading: bool,
}

/// The Agent Client Protocol's kinds of call. An unknown one is the agent's own word.
fn kind_in_words(kind: &str) -> &str {
    match kind {
        "read" => "lecture",
        "edit" => "modification",
        "delete" => "suppression",
        "move" => "déplacement",
        "search" => "recherche",
        "execute" => "commande",
        "think" => "réflexion",
        "fetch" => "lecture sur Internet",
        "switch_mode" => "changement de mode",
        "other" => "autre",
        kind => kind,
    }
}

/// Every field of `call` in parts: nothing is left out, credentials are hidden and hidden
/// characters written out.
pub(crate) fn shown_call(call: &Value) -> Shown {
    let mut shown = Shown {
        parts: Vec::new(),
        masked: false,
        misleading: false,
    };
    // `strict`: odd spaces written out too, and a path kept on its line.
    let mut add = |label: &str, text: &str, strict: bool| {
        let clean = decisions::redact_text(text);
        shown.masked |= clean != text;
        let mut written = Written::default();
        written.push(&clean, strict);
        shown.misleading |= written.misleading;
        shown.parts.push(part(label, written.text));
    };
    let pretty = |value: &Value| serde_json::to_string_pretty(value).unwrap_or_default();
    let one_line = |path: &str| path.replace('\n', "⟨U+000A⟩");
    let mut fields = call.as_object().cloned().unwrap_or_default();
    for unshown in ["toolCallId", "status", "sessionUpdate"] {
        fields.remove(unshown);
    }
    for (key, label) in [("title", "Titre"), ("kind", "Nature")] {
        if let Some(Value::String(text)) = fields.get(key) {
            let text = if key == "kind" {
                kind_in_words(text)
            } else {
                text
            };
            add(label, text, false);
            fields.remove(key);
        }
    }
    if let Some(mut input) = fields.remove("rawInput").filter(|input| !input.is_null()) {
        let command = input.as_object_mut().and_then(|input| {
            let command = input.get("command")?.as_str()?.to_owned();
            input.remove("command");
            Some(command)
        });
        if let Some(command) = command {
            add("Commande", &command, true);
        }
        match input {
            Value::String(text) => add("Entrée", &text, true),
            Value::Object(rest) if rest.is_empty() => {}
            rest => add("Entrée", &pretty(&rest), true),
        }
    }
    match fields.remove("content") {
        Some(Value::Array(items)) => {
            for mut item in items {
                let diff = item["type"] == "diff";
                let text = (item["type"] == "content" && item["content"]["type"] == "text")
                    .then(|| item["content"]["text"].as_str().map(str::to_owned))
                    .flatten()
                    .filter(|_| {
                        item.as_object().is_some_and(|o| o.len() == 2)
                            && item["content"].as_object().is_some_and(|o| o.len() == 2)
                    });
                if let Some(text) = text {
                    add("Contenu", &text, false);
                    continue;
                }
                if diff && let Some(item) = item.as_object_mut() {
                    for (key, label) in [
                        ("path", "Fichier"),
                        ("oldText", "Texte remplacé"),
                        ("newText", "Nouveau texte"),
                    ] {
                        if let Some(Value::String(text)) = item.get(key) {
                            if key == "path" {
                                add(label, &one_line(text), true);
                            } else {
                                add(label, text, false);
                            }
                            item.remove(key);
                        }
                    }
                    item.remove("type");
                }
                if !item.as_object().is_some_and(serde_json::Map::is_empty) {
                    add("Contenu", &pretty(&item), false);
                }
            }
        }
        Some(other) if !other.is_null() => add("Contenu", &pretty(&other), false),
        _ => {}
    }
    if let Some(places) = fields
        .remove("locations")
        .filter(|places| !places.is_null())
    {
        let lines: Option<Vec<String>> = places.as_array().and_then(|places| {
            places
                .iter()
                .map(|place| {
                    let plain = place
                        .as_object()?
                        .keys()
                        .all(|key| key == "path" || key == "line");
                    let path = one_line(place["path"].as_str().filter(|_| plain)?);
                    Some(match place["line"].as_u64() {
                        Some(line) => format!("{path}:{line}"),
                        None => path,
                    })
                })
                .collect()
        });
        match lines {
            Some(lines) if lines.is_empty() => {}
            Some(lines) => add("Emplacements", &lines.join("\n"), true),
            None => add("Emplacements", &pretty(&places), true),
        }
    }
    if !fields.is_empty() {
        add("Autres détails", &pretty(&Value::Object(fields)), false);
    }
    shown
}

/// The card of an agent's question, approving under the rules of a persona's: whole, unmasked
/// and shown as it is.
fn agent_card(untold: &Untold, deadline: &str) -> Card {
    let ask: &AgentAsk = &untold.ask;
    let one_line = |text: &str| text.replace(['\n', '\t'], " ");
    let mut card = Written::default();
    card.push(
        &format!(
            "L’agent « {} » demande votre accord pour la tâche « {} ».",
            one_line(&ask.agent),
            one_line(&ask.task_title)
        ),
        false,
    );
    card.misleading = untold.misleading;
    let head = units(&card.text);
    for part in &ask.parts {
        // Already written out by `shown_call`.
        card.block(&part.label, &part.text, false);
    }
    if let Some(name) = &ask.allow_name {
        card.line(
            &format!("« Autoriser » choisit l’option que l’agent appelle « {name} »."),
            false,
        );
    }
    card.line(&format!("Sans réponse avant {deadline} : refusé."), false);
    let refusal = if let Some(why) = &ask.why_not {
        Some(format!("{why} : vous pouvez seulement refuser."))
    } else {
        let why = if units(&card.text) > CHUNK {
            Some("L’appel ne tient pas en entier dans un message")
        } else if untold.ask.masked {
            Some("L’appel contient un secret, masqué ici")
        } else if card.misleading {
            Some("L’appel contient des caractères cachés ou trompeurs, écrits ici entre ⟨ ⟩")
        } else {
            None
        };
        why.map(page_only)
    };
    finish(ask.id.clone(), card, head, refusal, false)
}

fn page_only(why: &str) -> String {
    format!(
        "{why} : pour l’autoriser, ouvrez la page de Bosco. D’ici, vous pouvez seulement refuser."
    )
}

/// The card as written, cut to one message when it cannot approve, with why it cannot.
fn finish(id: String, card: Written, head: usize, refusal: Option<String>, always: bool) -> Card {
    let mut text = card.text;
    if let Some(refusal) = &refusal {
        // Room for the line that says why.
        let mut used = 0;
        text = text
            .chars()
            .take_while(|c| {
                used += c.len_utf16();
                used <= (CHUNK - 200).max(head)
            })
            .collect();
        text.push_str(&format!("\n\n{refusal}"));
    }
    let kept = units(&text);
    Card {
        id,
        blocks: card
            .blocks
            .into_iter()
            .filter(|(from, _)| *from < kept)
            .map(|(from, length)| (from, length.min(kept - from)))
            .filter(|(_, length)| *length > 0)
            .collect(),
        approving: refusal.is_none(),
        always,
        text,
    }
}

fn persona_name(host: &PersonaHost, persona: &Persona) -> String {
    let given = host
        .roster()
        .definition(persona)
        .and_then(|definition| definition.name.clone());
    given.unwrap_or_else(|| match persona.id() {
        "coordinator" => "Coordinateur".to_owned(),
        id => {
            let mut letters = id.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(letters).collect()
            })
        }
    })
}

/// A tool in words.
fn tool_words(tool: &str) -> String {
    match tool {
        "bash" => "exécuter une commande".to_owned(),
        "write" => "écrire un fichier".to_owned(),
        "edit" => "modifier un fichier".to_owned(),
        "fetch" => "aller chercher une adresse sur le web".to_owned(),
        _ => match tool
            .strip_prefix("mcp__")
            .and_then(|rest| rest.split_once("__"))
        {
            Some((server, tool)) => format!("utiliser l’outil « {tool} » du serveur « {server} »"),
            None => format!("utiliser {}", display::tool_name(tool)),
        },
    }
}

/// A character the card would not show as it is: what is approved must be what is read.
fn misleads(c: char) -> bool {
    !matches!(c, '\n' | '\t')
        && (display::invisible(c) || display::visible(&c.to_string()) != c.to_string())
}

/// A space a reader takes for the plain one, which a shell and a file system do not.
fn odd_space(c: char) -> bool {
    c.is_whitespace() && !matches!(c, ' ' | '\n' | '\t')
}

/// The card's words as they are written: Bosco's lines, and the call's own text in blocks that
/// keep every space and line.
#[derive(Default)]
struct Written {
    text: String,
    /// The blocks, in UTF-16 units.
    blocks: Vec<(usize, usize)>,
    misleading: bool,
}

impl Written {
    /// `text` with every misleading character written out, odd spaces too when `strict`.
    fn push(&mut self, text: &str, strict: bool) {
        for c in text.chars() {
            if misleads(c) || strict && odd_space(c) {
                self.misleading = true;
                self.text.push_str(&format!("⟨U+{:04X}⟩", u32::from(c)));
            } else {
                self.text.push(c);
            }
        }
    }

    fn line(&mut self, text: &str, strict: bool) {
        self.text.push('\n');
        self.push(text, strict);
    }

    /// A line naming a path: one that runs over lines could pass for Bosco's next one.
    fn path(&mut self, label: &str, path: &str) {
        self.misleading |= path.contains(['\n', '\t']);
        self.line(
            &format!("{label} : {}", path.replace('\n', "⟨U+000A⟩")),
            true,
        );
    }

    fn block(&mut self, label: &str, text: &str, strict: bool) {
        self.line(&format!("{label} :"), false);
        self.text.push('\n');
        let from = units(&self.text);
        self.push(text, strict);
        self.blocks.push((from, units(&self.text) - from));
    }
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The harness's reason as the page's card says it (`permissionReasonFr` in `chat-words.ts`).
fn reason_words(reason: &str) -> String {
    if reason == "no permission rule covers this call" {
        return "Aucune règle ne dit si cet appel est permis : à vous de décider.".to_owned();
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

/// What « Toujours » would allow, in one short sentence, from the harness's label: `None` when
/// that does not say it whole, and then it is not offered here.
fn reach(label: &str, tool: &str, persona: &str, folder: &str) -> Option<String> {
    let (scope, rule) = label.strip_prefix("Always (")?.split_once("): ")?;
    let resource = rule.strip_prefix(tool)?.strip_prefix(' ')?;
    let calls = match resource {
        "*" => "tous les appels à cet outil".to_owned(),
        // One file, by its whole path: a pattern or a second rule would say more than it reads.
        file if matches!(tool, "write" | "edit") && !file.contains(['*', '?', ';', '\n']) => {
            format!("cet outil sur le seul fichier {file}")
        }
        _ => return None,
    };
    let whom = match scope {
        "global" => "pour tous les personas, dans tous les dossiers".to_owned(),
        "project" => format!("pour tous les personas qui travaillent dans le dossier {folder}"),
        "agent" => format!("pour le persona {persona}, dans tous les dossiers"),
        "this agent in this workspace" => {
            format!("pour le persona {persona} seulement, dans le dossier {folder}")
        }
        _ => return None,
    };
    let said = format!("« Toujours » autorisera sans redemander {calls}, {whom}.");
    (units(&said) <= 400).then_some(said)
}

/// The file or folder a file call reaches, links followed, as the harness binds it.
fn reached(path: &str, folder: &Path) -> Option<PathBuf> {
    let cx = FloorContext {
        workspace: folder.to_path_buf(),
        home: std::env::var_os("HOME").map(PathBuf::from),
        ..FloorContext::default()
    };
    floor::resolve_path(path, &cx)
}

/// Whether a stored secret stands where masking would not reach it: in a name, or in a value that
/// is no text.
fn secret_elsewhere(value: &Value, holds: &dyn Fn(&str) -> bool) -> bool {
    match value {
        Value::Object(map) => map
            .iter()
            .any(|(name, value)| holds(name) || secret_elsewhere(value, holds)),
        Value::Array(items) => items.iter().any(|item| secret_elsewhere(item, holds)),
        Value::Number(number) => holds(&number.to_string()),
        _ => false,
    }
}

/// The card of `ask`, stored secrets hidden. It approves only a call it holds whole and shows as
/// it is, and offers Always only when it can say all that Always would allow.
fn permission_card(
    host: &PersonaHost,
    persona: &Persona,
    session: SessionId,
    ask: &PermissionAsk,
) -> Card {
    let folder = host.workspace(persona);
    let secrets = host
        .service(persona)
        .map(|service| service.secret_access(session, &folder));
    // What is masked here still runs as it was asked: such a call is his to see on the page.
    let masked = std::cell::Cell::new(false);
    let hide = |text: &str| {
        let mut shown = text.to_owned();
        if let Some(secrets) = &secrets {
            secrets.redact_in_place(&mut shown);
        }
        masked.set(masked.get() || shown != text);
        shown
    };
    let name = persona_name(host, persona);
    let mut card = Written::default();
    card.push(
        &format!("Le persona {name} demande à {}.", tool_words(&ask.tool)),
        false,
    );
    let head = units(&card.text);
    // Shortened by the harness, the arguments are no JSON any more, and half a stored secret
    // would pass the redaction: nothing of such a call is written.
    let parsed = serde_json::from_str::<Value>(&ask.arguments).ok();
    let cut = parsed.is_none();
    let command = ask.tool == "bash";
    let mut unresolved = false;
    if let Some(mut arguments) = parsed {
        let target = arguments["path"]
            .as_str()
            .filter(|_| {
                matches!(
                    ask.tool.as_str(),
                    "read" | "write" | "edit" | "grep" | "glob"
                )
            })
            .map(|path| (path.to_owned(), reached(path, &folder)));
        if let Some(secrets) = &secrets {
            let asked = arguments.clone();
            secrets.redact_json(&mut arguments);
            let holds = |text: &str| matches!(secrets.redact(text), std::borrow::Cow::Owned(_));
            if secret_elsewhere(&asked, &holds) {
                arguments = serde_json::json!({});
            }
            masked.set(masked.get() || arguments != asked);
        }
        // The texts of a call, each in its own block; all else as typed JSON.
        let texts: &[(&str, &str)] = match ask.tool.as_str() {
            "bash" => &[("command", "Commande")],
            "write" => &[("content", "Contenu")],
            "edit" => &[
                ("old_string", "Texte remplacé"),
                ("new_string", "Nouveau texte"),
            ],
            _ => &[],
        };
        if let Some(object) = arguments.as_object_mut() {
            if matches!(ask.tool.as_str(), "write" | "edit")
                && let Some(Value::String(path)) = object.get("path")
            {
                card.path("Chemin", path);
                object.remove("path");
            }
            for (field, label) in texts {
                if let Some(Value::String(text)) = object.get(*field) {
                    card.block(label, text, command);
                    object.remove(*field);
                }
            }
        }
        if !arguments.as_object().is_some_and(serde_json::Map::is_empty) {
            let json = serde_json::to_string_pretty(&arguments).unwrap_or_default();
            card.block("Arguments", &json, true);
        }
        match target {
            Some((asked, Some(target))) => {
                let root = folder.canonicalize().unwrap_or_else(|_| folder.clone());
                if target != root.join(&asked) {
                    card.path("Fichier visé", &hide(&target.to_string_lossy()));
                }
                if !confinement::confined(&target, &root) {
                    card.text.push_str("\n⚠️ Hors du dossier du persona.");
                }
            }
            Some((_, None)) => unresolved = true,
            None => {}
        }
        if command {
            card.path("Dossier", &hide(&folder.to_string_lossy()));
        }
    }
    if !ask.reason.is_empty() {
        card.line(&hide(&reason_words(&ask.reason)), false);
    }
    let mut always = false;
    if crate::web::conversations::always_may_answer(&ask.tool, true)
        && let Some(label) = &ask.always_label
        && let Some(said) = reach(
            &hide(label),
            &ask.tool,
            &name,
            &hide(&folder.to_string_lossy()),
        )
    {
        card.line(&said, true);
        always = true;
    }
    let why = if cut || units(&card.text) > CHUNK {
        Some("L’appel ne tient pas en entier dans un message")
    } else if unresolved {
        Some("Le fichier que vise cet appel ne peut pas être établi")
    } else if masked.get() {
        Some("L’appel contient un secret enregistré, masqué ici")
    } else if card.misleading {
        Some("L’appel contient des caractères cachés ou trompeurs, écrits ici entre ⟨ ⟩")
    } else {
        None
    };
    finish(
        ask.request_id.clone(),
        card,
        head,
        why.map(page_only),
        always,
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_secret_in_a_name_or_a_number_is_seen_where_masking_would_miss_it() {
        let holds = |text: &str| text.contains("4711");
        for hidden in [
            json!({"key-4711": 1}),
            json!({"a": [{"x4711": "y"}]}),
            json!({"pin": 4711}),
        ] {
            assert!(secret_elsewhere(&hidden, &holds), "{hidden}");
        }
        assert!(!secret_elsewhere(&json!({"pin": "4711", "n": 12}), &holds));
    }
}
