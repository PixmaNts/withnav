//! A persona's permission request, answered by buttons: the card says the whole call, and a press
//! by the owner, in the card's own place, answers that very request once. What cannot be read
//! whole on the card can only be refused from here. Nothing written is ever read as an answer.
//!
//! The cards are kept in memory: after a restart, a press finds none and nothing runs.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use assistant_core::display;
use serde_json::{Value, json};
use tokio::sync::oneshot;
use withnav_harness::agent::permissions::PermissionDecision;
use withnav_harness::session::SessionId;

use super::{CHUNK, ChannelError, Claim, Inner, Place, TURN, Target};
use crate::host::{HostError, PermissionAsk};
use crate::persona_host::PersonaHost;
use crate::personas::Persona;

/// `perm:<request id>:<o|a|r>`, 33 bytes: nothing secret, and under Telegram's 64.
pub(super) const PREFIX: &str = "perm:";

pub(super) const STILL_WAITING: &str = "Pas reçu : la conversation attend votre réponse à une \
    demande d’autorisation ou à une question. Répondez par les boutons de la demande ou sur la \
    page de Bosco, puis réécrivez. Un message écrit ne répond à rien.";
const GONE: &str = "Cette demande n’attend plus (déjà réglée, remplacée, ou Bosco a redémarré) : \
    rien n’est exécuté.";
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
    /// The part that comes from the call, in UTF-16 units: drawn as a quotation, so no line of
    /// it passes for a sentence of Bosco.
    quoted: (usize, usize),
    /// The whole call is in `text`: it may be allowed from here.
    approving: bool,
    always: bool,
}

/// One card whose buttons wait.
pub(super) struct Open {
    key: String,
    target: Target,
    message: Option<i64>,
    approving: bool,
    always: bool,
    answer: oneshot::Sender<Press>,
}

pub(super) type Cards = Arc<Mutex<HashMap<String, Open>>>;

impl Inner {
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
        if card.quoted.1 > 0 {
            body["entities"] = json!([
                {"type": "blockquote", "offset": card.quoted.0, "length": card.quoted.1}
            ]);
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
            let fits = cards.get(id).map(|open| {
                let topic = (message["is_topic_message"] == true)
                    .then(|| message["message_thread_id"].as_i64())
                    .flatten();
                let here = message.pointer("/chat/id").and_then(Value::as_i64)
                    == Some(open.target.chat_id)
                    && topic == open.target.topic
                    && open
                        .message
                        .is_none_or(|id| message["message_id"].as_i64() == Some(id));
                match choice {
                    "o" if here && open.approving => Some(Choice::Once),
                    "a" if here && open.approving && open.always => Some(Choice::Always),
                    "r" if here => Some(Choice::Refuse),
                    _ => None,
                }
            });
            match fits {
                Some(Some(choice)) => Ok(cards.remove(id).map(|open| (open, choice))),
                Some(None) => Err(NOT_HERE),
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
        let (decision, said) = match press.choice {
            Choice::Once => (PermissionDecision::AllowOnce, "✅ Autorisé une fois."),
            Choice::Always => (PermissionDecision::AllowAlways, "✅ Toujours autorisé."),
            Choice::Refuse => (
                PermissionDecision::Reject {
                    message: Some("The owner declined this.".into()),
                },
                "❌ Refusé.",
            ),
        };
        let (taken, took) = oneshot::channel();
        let turn = host.decide(persona, session, ask, decision, TURN, || {
            let _ = taken.send(());
        });
        let settle = async {
            if took.await.is_ok() {
                self.answer_callback(&press.query, None).await;
                self.settle(&press.message, said).await;
            }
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

/// `text` with every character that [`misleads`] written out.
fn shown(text: &str, command: bool) -> String {
    text.chars()
        .map(|c| {
            if misleads(c) || command && c.is_whitespace() && !matches!(c, ' ' | '\n' | '\t') {
                format!("⟨U+{:04X}⟩", u32::from(c))
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// Every argument of the call, one field a line; a value's own lines are set in, so none passes
/// for another field.
fn fields(arguments: &Value) -> String {
    let field = |name: &str, value: &Value| {
        let label = match name {
            "command" => "Commande",
            "path" => "Chemin",
            "url" => "Adresse",
            "content" => "Contenu",
            "old_string" => "Texte remplacé",
            "new_string" => "Nouveau texte",
            other => other,
        };
        let label = label.replace('\n', "\n    ");
        let value = value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned);
        format!("{label} : {}", value.replace('\n', "\n    "))
    };
    match arguments.as_object() {
        Some(object) if object.is_empty() => "(aucun argument)".to_owned(),
        Some(object) => object
            .iter()
            .map(|(name, value)| field(name, value))
            .collect::<Vec<_>>()
            .join("\n"),
        None => arguments.to_string(),
    }
}

/// The card of `ask`, stored secrets hidden. It approves only a call it holds whole and shows as
/// it is, and offers Always where the page's card does.
fn permission_card(
    host: &PersonaHost,
    persona: &Persona,
    session: SessionId,
    ask: &PermissionAsk,
) -> Card {
    let secrets = host
        .service(persona)
        .map(|service| service.secret_access(session, &host.workspace(persona)));
    let hide = |text: &mut String| {
        if let Some(secrets) = &secrets {
            secrets.redact_in_place(text);
        }
    };
    // Shortened by the harness, the arguments are no JSON any more.
    let parsed = serde_json::from_str::<Value>(&ask.arguments).ok();
    let cut = parsed.is_none();
    let mut call = match parsed {
        Some(mut arguments) => {
            if let Some(secrets) = &secrets {
                secrets.redact_json(&mut arguments);
            }
            fields(&arguments)
        }
        // Half a stored secret would pass the redaction: nothing of a cut call is written.
        None => String::new(),
    };
    hide(&mut call);
    let always =
        ask.always_label.is_some() && crate::web::conversations::always_may_answer(&ask.tool, true);
    if always && let Some(label) = &ask.always_label {
        let mut rules = label
            .split_once(": ")
            .map_or(label.as_str(), |(_, rules)| rules)
            .to_owned();
        hide(&mut rules);
        call.push_str(&format!("\n« Toujours » enregistre : {rules}"));
    }
    if ask.reason != "no permission rule covers this call" && !ask.reason.is_empty() {
        let mut reason = ask.reason.clone();
        hide(&mut reason);
        call.push_str(&format!("\nMotif : {reason}"));
    }
    // A shell reads any other space as part of a word.
    let misleading = call.chars().any(misleads)
        || ask.tool == "bash"
            && call
                .chars()
                .any(|c| c.is_whitespace() && !matches!(c, ' ' | '\n' | '\t'));
    let call = shown(&call, ask.tool == "bash");
    let head = format!(
        "Le persona {} demande à {}.\n",
        shown(&persona_name(host, persona), false),
        shown(&tool_words(&ask.tool), false),
    );
    let units = |text: &str| text.encode_utf16().count();
    let fits = units(&head) + units(&call) <= CHUNK;
    let why = if cut || !fits {
        Some("L’appel ne tient pas en entier dans un message")
    } else if misleading {
        Some("L’appel contient des caractères cachés ou trompeurs, écrits ici entre ⟨ ⟩")
    } else {
        None
    };
    let mut kept = 0;
    let mut used = units(&head);
    // The room of the line that sends him to the page.
    let room = if why.is_some() { CHUNK - 200 } else { CHUNK };
    for (index, c) in call.char_indices() {
        used += c.len_utf16();
        if used > room {
            break;
        }
        kept = index + c.len_utf8();
    }
    let call = &call[..kept];
    let mut text = format!("{head}{call}");
    if let Some(why) = why {
        text.push_str(&format!(
            "\n\n{why} : pour l’autoriser, ouvrez la page de Bosco. D’ici, vous pouvez seulement \
             refuser."
        ));
    }
    Card {
        id: ask.request_id.clone(),
        quoted: (units(&head), units(call)),
        approving: why.is_none(),
        always,
        text,
    }
}
