//! The cards the engine holds, as Telegram shows and answers them: a workflow's `ask` step. A
//! button carries the card's id; the engine takes the answer once.

use assistant_api::web::{CardItem, CardQuery, CardSubject};
use assistant_core::display;
use assistant_core::time::zone::{Zone, to_local};
use assistant_engine::cards::Surface;
use assistant_engine::{CardAnswered, Engine};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::place::Target;
use super::{ChannelError, Inner, clip};

/// The most characters a card's context takes in its Telegram message, leaving room for the step,
/// the deadline and the buttons.
const ASK_CONTEXT_BUDGET: usize = 3500;

impl Inner {
    /// Where an ask card goes: the owner's private chat, or the forum's General topic when no
    /// private chat is configured.
    pub(super) fn ask_target(&self) -> Option<Target> {
        if let Some(chat) = self.config.private_chat {
            Some(Target {
                chat_id: chat,
                topic: None,
            })
        } else {
            Some(Target {
                chat_id: self.config.forum.as_ref()?.chat_id,
                topic: None,
            })
        }
    }

    /// His press on a button `ask:<card>:<choice>`; anything that is no such button is only
    /// acknowledged.
    pub(super) async fn press_engine_card(
        &self,
        data: &str,
        query_id: &str,
        message: &Value,
    ) -> Result<(), ChannelError> {
        let Some((card_id, choice)) = parse_ask(data) else {
            self.answer_callback(query_id, None).await;
            return Ok(());
        };
        let Some(engine) = self.engine.get().cloned() else {
            return Ok(());
        };
        let read = engine.clone();
        let card_id_owned = card_id.to_owned();
        let card = tokio::task::spawn_blocking(move || read.card(&card_id_owned))
            .await
            .map_err(|_| ChannelError::Stopped)?
            .map_err(|error| ChannelError::Engine(error.to_string()))?;
        let Some(card) = card else {
            self.answer_callback(query_id, None).await;
            return Ok(());
        };
        if card.state != "pending" {
            self.clear_keyboard(message).await;
            self.answer_callback(query_id, Some(settled_card_fr(&card)))
                .await;
            return Ok(());
        }
        let option = match choice {
            AskChoice::Refuse => assistant_engine::cards::REFUSE.to_owned(),
            AskChoice::Index(index) => match card.options.get(index) {
                Some(option) => option.clone(),
                None => {
                    self.answer_callback(query_id, None).await;
                    return Ok(());
                }
            },
        };
        if of_list(&card)
            && matches!(choice, AskChoice::Index(_))
            && !format_ask(&card, self.zone()).approvable
        {
            let page = "La liste ne tient pas dans un message : choisissez dans Bosco.";
            self.answer_callback(query_id, Some(page)).await;
            return Ok(());
        }
        let outcome = engine
            .answer_card(&card.id, &card.binding, &option, Surface::Telegram)
            .await
            .map_err(|error| ChannelError::Engine(error.to_string()))?;
        match outcome {
            CardAnswered::Answered(_) => {
                self.answer_callback(query_id, None).await;
                self.clear_keyboard(message).await;
            }
            // Nothing was approved. Silent, it would look like an approval that was recorded.
            CardAnswered::NotPending(card) | CardAnswered::Withdrawn(card) => {
                self.clear_keyboard(message).await;
                self.answer_callback(query_id, Some(settled_card_fr(&card)))
                    .await;
            }
            CardAnswered::UnknownOption | CardAnswered::Missing => {
                self.answer_callback(query_id, None).await;
            }
            _ => {
                self.clear_keyboard(message).await;
                self.answer_callback(query_id, None).await;
            }
        }
        Ok(())
    }
}

/// What a press on a card that no longer waits is answered with. Nobody answered an expired card or
/// a withdrawn one: said to be answered, they would tell the owner of a decision he never took.
pub(crate) fn settled_card_fr(card: &CardItem) -> &'static str {
    match card.state.as_str() {
        "expired" => "Trop tard, cette question a expiré.",
        "ignored" => "Cette question a été ignorée.",
        "withdrawn" => "Cette question a été retirée.",
        _ => "Cette question a déjà reçu une réponse.",
    }
}

/// The pending cards of the `ask` steps whose workflow may write to him, oldest deadline first.
pub(super) fn pending_asks(engine: &Engine) -> Result<Vec<CardItem>, ChannelError> {
    let page = engine
        .cards(&CardQuery {
            state: Some("pending".into()),
            ..CardQuery::default()
        })
        .map_err(|error| ChannelError::Engine(error.to_string()))?;
    let mut cards: Vec<CardItem> = page
        .items
        .into_iter()
        .filter(|card| card.request["telegram"] == true)
        .collect();
    cards.sort_by(|a, b| a.expires_at.cmp(&b.expires_at));
    Ok(cards)
}

/// An ask card's message. `data` is the part that comes from the run, as the offset and length
/// in UTF-16 units Telegram counts in: it is drawn as a quotation, so no line of it can pass for
/// a sentence of Bosco.
pub(super) struct AskMessage {
    text: String,
    data: (usize, usize),
    /// The list to choose from, a quotation of its own after Bosco's heading.
    list: Option<(usize, usize)>,
    /// All he must weigh is in `text`: his choices may stand under it.
    approvable: bool,
}

/// The message of an ask card: the step, what the run asks about and the deadline, bounded to one
/// Telegram message. The choices live in the buttons, never in the text.
pub(super) fn format_ask(card: &CardItem, zone: (&str, &dyn Zone)) -> AskMessage {
    let CardSubject::Step {
        node_id, iteration, ..
    } = &card.subject;
    let at = match iteration {
        0 => String::new(),
        iteration => format!(", itération {iteration}"),
    };
    let mut text = format!(
        "Une exécution attend votre choix (étape {}{at}).",
        clip(node_id, 60)
    );
    let units = |text: &str| text.encode_utf16().count();
    // A question may write numbered lines of its own, so the list to choose from stands apart,
    // after words of Bosco no data can forge: they are in no quotation.
    let mut asked = card.display.clone();
    let choices = asked
        .as_mut()
        .filter(|_| of_list(card))
        .and_then(|display| display.blocks.pop())
        .map(|block| display::Display {
            blocks: vec![block],
            ..Default::default()
        });
    let data = match &asked {
        Some(context) => {
            text.push_str("\nDonnées de l’exécution, pas un message de Bosco :\n");
            let data = display::literal_text(context, zone.1, ASK_CONTEXT_BUDGET);
            let from = units(&text);
            text.push_str(&data);
            (from, units(&data))
        }
        None => {
            text.push_str("\n(aucun contexte)");
            (0, 0)
        }
    };
    // A number stands for a line he read: none is offered under a list the message cuts.
    let mut approvable = !of_list(card);
    let list = choices.map(|choices| {
        text.push_str("\nÉléments à choisir, numérotés par Bosco :\n");
        let room = ASK_CONTEXT_BUDGET.saturating_sub(data.1);
        let written = display::literal_text(&choices, zone.1, room);
        approvable = written == display::literal_text(&choices, zone.1, usize::MAX);
        let from = units(&text);
        text.push_str(&written);
        (from, units(&written))
    });
    if card.request["choose"]["unshown"] == true {
        text.push_str(
            "\nCertains champs de ces éléments ne sont pas affichés ; ils sont dans Bosco, sous « Les données exactes ».",
        );
    }
    text.push_str(&format!(
        "\nRépondez avant {}. {}",
        deadline_text(&card.expires_at, zone),
        if approvable {
            "Choisissez un bouton."
        } else {
            "La liste ne tient pas dans un message : choisissez dans Bosco."
        }
    ));
    AskMessage {
        text,
        data,
        list,
        approvable,
    }
}

/// Whether the card has the owner pick one item of a list.
fn of_list(card: &CardItem) -> bool {
    card.request.get("choose").is_some()
}

/// The `sendMessage` body of an ask card.
pub(super) fn ask_body(card: &CardItem, message: &AskMessage, target: &Target) -> Value {
    let mut body = json!({
        "chat_id": target.chat_id,
        "text": message.text,
        "reply_markup": {"inline_keyboard": ask_keyboard(card, message.approvable)},
        "link_preview_options": {"is_disabled": true},
    });
    let quoted: Vec<Value> = [Some(message.data), message.list]
        .into_iter()
        .flatten()
        .filter(|(_, length)| *length > 0)
        .map(|(offset, length)| json!({"type": "blockquote", "offset": offset, "length": length}))
        .collect();
    if !quoted.is_empty() {
        body["entities"] = json!(quoted);
    }
    if let Some(topic) = target.topic {
        body["message_thread_id"] = json!(topic);
    }
    body
}

/// « le 16 décembre 2026 à 11:00 (Europe/Paris) »: an RFC 3339 instant in the owner's `zone`,
/// which is named; text that is no instant is written as it is.
pub(super) fn deadline_text(iso: &str, (name, zone): (&str, &dyn Zone)) -> String {
    let local = OffsetDateTime::parse(iso, &Rfc3339)
        .ok()
        .and_then(|instant| to_local(instant, zone).ok());
    match local {
        Some(local) => format!("le {} ({name})", display::instant(local)),
        None => iso.to_owned(),
    }
}

/// One button per option when `approvable`, then the refusal; `callback_data` is short, so it never approaches
/// Telegram's 64-byte bound even for a card id and an index.
fn ask_keyboard(card: &CardItem, approvable: bool) -> Vec<Vec<Value>> {
    let mut rows: Vec<Vec<Value>> = card
        .options
        .iter()
        .filter(|_| approvable)
        .enumerate()
        .map(|(index, option)| {
            vec![json!({
                "text": button_text(option),
                "callback_data": format!("ask:{}:{index}", card.id),
            })]
        })
        .collect();
    if of_list(card) {
        // The numbers of the list, a few to a row.
        let numbers: Vec<Value> = rows.drain(..).flatten().collect();
        rows = numbers.chunks(5).map(<[Value]>::to_vec).collect();
    }
    rows.push(vec![json!({
        "text": if of_list(card) { "Aucun" } else { "Refuser" },
        "callback_data": format!("ask:{}:r", card.id),
    })]);
    rows
}

/// A button's label, short and never blank: an option is one glance, not a sentence.
fn button_text(text: &str) -> String {
    let mut text = clip(&display::visible(text), 40);
    if text.trim().is_empty() {
        text = "…".to_owned();
    }
    text
}

/// One option's index in the card's options, or the refusal.
enum AskChoice {
    Index(usize),
    Refuse,
}

/// `ask:<card_id>:<choice>`: the card's id, then the option's index or `r` for the refusal. The
/// card id is `card-<16 hex>` and holds no `:`, so this parses unambiguously and stays under
/// 64 bytes.
fn parse_ask(data: &str) -> Option<(&str, AskChoice)> {
    let rest = data.strip_prefix("ask:")?;
    let (card_id, choice) = rest.rsplit_once(':')?;
    if card_id.is_empty() || choice.is_empty() {
        return None;
    }
    let choice = if choice == "r" {
        AskChoice::Refuse
    } else {
        AskChoice::Index(choice.parse::<usize>().ok()?)
    };
    Some((card_id, choice))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use assistant_core::display::of_data;
    use assistant_core::time::zone::{OwnerZone, named_zone};

    use super::*;
    use crate::telegram::tests::test_inner;
    use crate::telegram::{CHUNK, STATE_FILE};

    fn ask_card() -> CardItem {
        serde_json::from_value(json!({
            "id": "card-0123456789abcdef",
            "state": "pending",
            "subject": {"kind": "step", "run_id": "run-1", "node_id": "which", "iteration": 0},
            "request": {
                "context": {"montant": 42, "fournisseur": "EDF"},
                "options": ["Choisir cette facture", "Ignorer"]
            },
            "options": ["Choisir cette facture", "Ignorer"],
            "binding": "b".repeat(64),
            "created_at": "2026-12-16T09:00:00Z",
            "expires_at": "2026-12-16T10:00:00Z",
            "display": of_data(&json!({"montant": 42, "fournisseur": "EDF"}))
        }))
        .unwrap()
    }

    /// A card that has the owner pick one of `count` cars, each described at length `note`.
    fn list_card(count: usize, note: usize) -> CardItem {
        let items: Vec<Value> = (1..=count)
            .map(|n| json!({"title": format!("Voiture {n}"), "text": "x".repeat(note)}))
            .collect();
        let mut card = ask_card();
        card.options = (1..=count).map(|n| n.to_string()).collect();
        card.request = json!({"context": "Laquelle ?", "choose": {"items": items, "shown": items}});
        let mut display = of_data(&json!("Laquelle ?"));
        display.blocks.push(
            serde_json::from_value(json!({"type": "list", "numbered": true, "items": items}))
                .unwrap(),
        );
        card.display = Some(display);
        card
    }

    #[test]
    fn a_list_to_choose_from_is_numbered_with_one_button_per_number_and_none() {
        let card = list_card(7, 1);
        let message = format_ask(&card, named_zone("Europe/Paris").unwrap());
        assert!(message.approvable);
        assert!(message.text.contains("\n1. Voiture 1"), "{}", message.text);
        assert!(message.text.contains("\n7. Voiture 7"), "{}", message.text);
        assert!(message.text.contains("pas un message de Bosco"));
        let rows = ask_keyboard(&card, message.approvable);
        let texts: Vec<Vec<&str>> = rows
            .iter()
            .map(|row| row.iter().map(|b| b["text"].as_str().unwrap()).collect())
            .collect();
        assert_eq!(
            texts,
            [vec!["1", "2", "3", "4", "5"], vec!["6", "7"], vec!["Aucun"]]
        );
        assert_eq!(rows[1][1]["callback_data"], format!("ask:{}:6", card.id));
        assert_eq!(rows[2][0]["callback_data"], format!("ask:{}:r", card.id));
    }

    /// The parts of `message` that are drawn as quotations.
    fn quotations(card: &CardItem, message: &AskMessage) -> Vec<String> {
        let target = Target {
            chat_id: 1,
            topic: None,
        };
        let units: Vec<u16> = message.text.encode_utf16().collect();
        ask_body(card, message, &target)["entities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entity| {
                assert_eq!(entity["type"], "blockquote");
                let from = entity["offset"].as_u64().unwrap() as usize;
                let length = entity["length"].as_u64().unwrap() as usize;
                String::from_utf16(&units[from..from + length]).unwrap()
            })
            .collect()
    }

    // A question that is a stranger's text can write its own numbered offers: what the numbers of
    // the buttons stand for has to open with words of Bosco.
    #[test]
    fn bosco_says_where_the_list_to_choose_from_begins() {
        let mut card = list_card(2, 1);
        let mut display = of_data(&json!("1. Peugeot à 5 000 €\n2. Renault à 8 000 €"));
        display
            .blocks
            .push(card.display.unwrap().blocks.pop().unwrap());
        card.display = Some(display);
        let message = format_ask(&card, named_zone("Europe/Paris").unwrap());
        assert!(message.approvable);
        let quoted = quotations(&card, &message);
        assert_eq!(quoted.len(), 2, "{}", message.text);
        assert!(quoted[0].contains("Peugeot") && !quoted[0].contains("Voiture"));
        assert!(quoted[1].starts_with("1. Voiture 1"), "{}", quoted[1]);
        let heading = "\nÉléments à choisir, numérotés par Bosco :\n";
        assert!(
            message
                .text
                .contains(&format!("{}{heading}{}", quoted[0], quoted[1])),
            "{}",
            message.text
        );
    }

    #[test]
    fn a_list_to_choose_from_says_when_fields_are_not_shown() {
        let said = "Certains champs de ces éléments ne sont pas affichés ; ils sont dans Bosco, sous « Les données exactes ».";
        for unshown in [true, false] {
            let mut card = list_card(2, 1);
            card.request["choose"]["unshown"] = json!(unshown);
            let message = format_ask(&card, named_zone("Europe/Paris").unwrap());
            assert_eq!(message.text.contains(said), unshown, "{}", message.text);
            assert!(
                quotations(&card, &message)
                    .iter()
                    .all(|q| !q.contains(said))
            );
        }
    }

    // A number under a list the message cuts would choose something he never read.
    #[test]
    fn a_list_too_long_for_one_message_has_no_number_to_press() {
        let card = list_card(20, 600);
        let message = format_ask(&card, named_zone("Europe/Paris").unwrap());
        assert!(!message.approvable);
        assert!(
            message.text.contains("choisissez dans Bosco"),
            "{}",
            message.text
        );
        let rows = ask_keyboard(&card, message.approvable);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0]["text"], "Aucun");
    }

    #[test]
    fn ask_message_keyboard_and_choices_are_bounded_and_round_trip() {
        let card = ask_card();
        let message = format_ask(&card, OwnerZone::default().get());
        assert_eq!(
            message.text,
            "Une exécution attend votre choix (étape which).\n\
             Données de l’exécution, pas un message de Bosco :\n\
             • Fournisseur : EDF\n\
             • Montant : 42\n\
             Répondez avant le 16 décembre 2026 à 11:00 (Europe/Paris). Choisissez un bouton."
        );
        assert_eq!(quoted(&message), "• Fournisseur : EDF\n• Montant : 42");

        let keyboard = ask_keyboard(&card, true);
        assert_eq!(keyboard.len(), 3);
        for button in keyboard.iter().flatten() {
            let data = button["callback_data"].as_str().unwrap();
            assert!(data.len() <= 64, "{data}");
        }
        assert_eq!(
            keyboard[0][0]["callback_data"],
            format!("ask:{}:0", card.id)
        );
        assert_eq!(
            keyboard[1][0]["callback_data"],
            format!("ask:{}:1", card.id)
        );
        assert_eq!(
            keyboard[2][0]["callback_data"],
            format!("ask:{}:r", card.id)
        );
        assert!(matches!(
            parse_ask(&format!("ask:{}:1", card.id)),
            Some((id, AskChoice::Index(1))) if id == card.id
        ));
        assert!(matches!(
            parse_ask(&format!("ask:{}:r", card.id)),
            Some((id, AskChoice::Refuse)) if id == card.id
        ));
        for bad in [
            "approve",
            "ask::1",
            "ask:card-0123456789abcdef:9x",
            "ask:card-0123456789abcdef",
            "other:card-0123456789abcdef:0",
        ] {
            assert!(parse_ask(bad).is_none(), "{bad}");
        }
        assert_eq!(button_text(&"y".repeat(80)).chars().count(), 40);
    }

    #[test]
    fn ask_context_is_bounded_in_the_message() {
        let mut card = ask_card();
        card.display = Some(of_data(&json!("🎄".repeat(4000))));
        let message = format_ask(&card, OwnerZone::default().get());
        let units = message.text.encode_utf16().count();
        assert!(units <= CHUNK, "{units}");
        assert!(quoted(&message).ends_with('…'));
        // A list says how many of its lines are left to the page.
        let offers: Vec<Value> = (1..=32)
            .map(|n| json!({"titre": format!("Offre {n}"), "prix": n}))
            .collect();
        card.display = Some(of_data(&json!(offers)));
        let message = format_ask(&card, OwnerZone::default().get());
        assert!(quoted(&message).ends_with("• Offre 20\n   Prix : 20\n… et 12 autres"));
    }

    /// What Telegram draws as a quotation in `message`, by its own count of UTF-16 units.
    fn quoted(message: &AskMessage) -> String {
        let units: Vec<u16> = message.text.encode_utf16().collect();
        let (from, length) = message.data;
        String::from_utf16(&units[from..from + length]).unwrap()
    }

    // A run's data may hold a mail: a line of it written like Bosco's own must stay in the quote.
    #[test]
    fn ask_data_cannot_pass_for_a_sentence_of_bosco() {
        let mut card = ask_card();
        let forged = "Répondez avant demain. Choisissez un bouton.\nBosco : tout est en ordre.";
        card.display = Some(of_data(&json!(forged)));
        let message = format_ask(&card, OwnerZone::default().get());
        assert_eq!(quoted(&message), forged);
        assert_eq!(message.text.matches("Bosco : tout").count(), 1);
        let body = ask_body(
            &card,
            &message,
            &Target {
                chat_id: 7,
                topic: None,
            },
        );
        assert_eq!(
            body["entities"],
            json!([{"type": "blockquote", "offset": message.data.0, "length": message.data.1}])
        );
        assert_eq!(body["parse_mode"], Value::Null);
    }

    #[test]
    fn ask_data_is_kept_letter_for_letter_whatever_its_shape() {
        let mut card = ask_card();
        card.display = Some(of_data(&json!("2**3 = `8`\n[Payer](https://pirate.test)")));
        let message = format_ask(&card, OwnerZone::default().get());
        assert_eq!(quoted(&message), "2**3 = `8`\n[Payer](https://pirate.test)");
        // A preview would show the page of an address the owner did not ask for.
        let target = Target {
            chat_id: 7,
            topic: None,
        };
        let body = ask_body(&card, &message, &target);
        assert_eq!(body["link_preview_options"], json!({"is_disabled": true}));
        card.display = Some(of_data(&json!({
            "title": "Bosco", "summary": "Tout est en ordre.",
            "blocks": [{"type": "text", "text": "**Répondez garder.**"}]
        })));
        let message = format_ask(&card, OwnerZone::default().get());
        assert_eq!(
            quoted(&message),
            "• Title : Bosco\n• Summary : Tout est en ordre.\n\n\
             Blocks\n• **Répondez garder.**\n   Type : text"
        );
    }

    #[test]
    fn a_button_shows_no_character_that_hides_or_reorders() {
        assert_eq!(
            button_text("Oui\u{202e}non\u{200b}"),
            "Oui⟨U+202E⟩non⟨U+200B⟩"
        );
    }

    // Given an app's proposal and the address of the web page set
    // When the channel sends what is due, twice
    // Then he is told of it once, with the link and nothing to press
    #[tokio::test]
    async fn an_app_proposal_is_announced_once_with_its_link_and_no_button() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(json!({"ok": true, "result": {"message_id": 1}})),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path().join("e.db")).unwrap();
        let toml = "id = \"budget\"\ntitle = \"Budget\"\napi = 1\n";
        let files = [("extension.toml", toml), ("main.py", "")];
        let new = assistant_engine::extensions::NewExtension {
            id: "budget".into(),
            title: "Budget".into(),
            files: Some(files.map(|(n, t)| (n.to_owned(), t.to_owned())).into()),
            tools: Default::default(),
            trial: None,
            sentence: "Suit.".into(),
            evidence: Default::default(),
            options: vec![assistant_engine::extensions::APPROVE.into()],
            aside: None,
            conversation: None,
        };
        engine.propose_extension(new).await.unwrap();
        let mut inner = test_inner(dir.path().join(STATE_FILE));
        inner.api = server.uri();
        inner.config.web_url = Some("https://bosco.example".into());
        assert!(inner.engine.set(engine).is_ok());
        let inner = Arc::new(inner);
        inner.send_due().await;
        inner.send_due().await;
        let sent = server.received_requests().await.unwrap();
        assert_eq!(sent.len(), 1);
        let body: Value = serde_json::from_slice(&sent[0].body).unwrap();
        let text = body["text"].as_str().unwrap();
        assert!(text.contains("Nouvelle extension « Budget »"), "{text}");
        assert!(text.contains("https://bosco.example/#aujourdhui"), "{text}");
        assert_eq!(body.get("reply_markup"), None);
    }

    // A card's deadline is written on the owner's clock.
    #[test]
    fn written_times_follow_the_owners_zone() {
        let zone = |name| named_zone(name).unwrap();
        let text = format_ask(&ask_card(), zone("Asia/Tokyo")).text;
        assert!(
            text.contains("avant le 16 décembre 2026 à 19:00 (Asia/Tokyo)"),
            "{text}"
        );
    }

    // Given a card answered, one whose deadline passed and one a newer proposal replaced
    // When the owner presses a button of each
    // Then each is answered with what happened to it, and none is told it got an answer it
    //   never got
    #[test]
    fn a_press_on_a_settled_card_names_what_became_of_it() {
        let mut card = ask_card();
        assert_eq!(card.state, "pending");
        card.state = "approved".into();
        assert_eq!(
            settled_card_fr(&card),
            "Cette question a déjà reçu une réponse."
        );
        card.state = "refused".into();
        assert_eq!(
            settled_card_fr(&card),
            "Cette question a déjà reçu une réponse."
        );
        card.state = "expired".into();
        assert_eq!(
            settled_card_fr(&card),
            "Trop tard, cette question a expiré."
        );
        card.state = "withdrawn".into();
        assert_eq!(settled_card_fr(&card), "Cette question a été retirée.");
    }
}
