//! The cards the engine holds, as Telegram shows and answers them: a workflow's `ask` step and
//! an app's proposal. A button carries the card's id; the engine takes the answer once.

use assistant_api::web::{CardItem, CardQuery, CardSubject};
use assistant_core::display;
use assistant_core::time::zone::{Zone, to_local};
use assistant_engine::cards::Surface;
use assistant_engine::{CardAnswered, Engine};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::place::Target;
use super::{CHUNK, ChannelError, Inner, clip};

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
        let answerable = matches!(card.subject, CardSubject::Step { .. }) || of_extension(&card);
        if card.state != "pending" || !answerable {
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
        // A button of an older message, or a forged one: the same rule as the keyboard's.
        if of_extension(&card)
            && matches!(choice, AskChoice::Index(_))
            && !format_extension(&engine, &card, self.zone())?.approvable
        {
            let page = "Cette carte ne tient pas dans un message : approuvez-la dans Bosco.";
            self.answer_callback(query_id, Some(page)).await;
            return Ok(());
        }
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
            CardAnswered::NotPending(card)
            | CardAnswered::Withdrawn(card)
            | CardAnswered::StaleBase(card)
            | CardAnswered::Invalidated(card) => {
                self.clear_keyboard(message).await;
                self.answer_callback(query_id, Some(settled_card_fr(&card)))
                    .await;
            }
            CardAnswered::UnknownOption | CardAnswered::Missing => {
                self.answer_callback(query_id, None).await;
            }
            // Nothing changed and the card still waits: he may answer it again.
            CardAnswered::Rejected(why) => {
                let why = why.first().map_or("", |problem| problem.message.as_str());
                self.answer_callback(query_id, Some(&clip(why, 180))).await;
            }
            _ => {
                self.clear_keyboard(message).await;
                self.answer_callback(query_id, None).await;
            }
        }
        Ok(())
    }
}

/// Whether `card` proposes, changes or removes an extension: its options are ways to approve, and
/// he may answer it here when all he must weigh fits one message ([`format_extension`]).
pub(super) fn of_extension(card: &CardItem) -> bool {
    card.change
        .as_ref()
        .is_some_and(|change| change.target_kind == assistant_engine::extensions::KIND)
}

/// The text of an extension's card as Telegram sends it.
#[cfg(test)]
pub(crate) fn extension_text(engine: &Engine, card: &CardItem) -> String {
    let zone = engine.owner_zone();
    format_extension(engine, card, zone)
        .map(|message| message.text)
        .unwrap_or_default()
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

/// The message of an extension's card: what it does, what it may do in Bosco's own sentences, every
/// warning, a figure he can compare and what becomes of his data. The rest is on the page. When
/// one of these does not fit whole, the message names none of them and offers no approval: a right
/// cut in half would be approved unread (review of 2026-12-23).
pub(super) fn format_extension(
    engine: &Engine,
    card: &CardItem,
    zone: (&str, &dyn Zone),
) -> Result<AskMessage, ChannelError> {
    let read = engine.proposed_extension(&card.id);
    let proposed = read.map_err(|error| ChannelError::Engine(error.to_string()))?;
    let (Some(proposed), Some(change)) = (proposed, &card.change) else {
        return Ok(AskMessage {
            text: "Une extension attend votre réponse, mais ce qu’elle propose est illisible : ouvrez Bosco.".to_owned(),
            data: (0, 0),
            list: None,
            approvable: false,
        });
    };
    let units = |text: &str| text.encode_utf16().count();
    let visible = |text: &str| display::visible(text);
    let mut text = format!("{}\n", change.starts);
    // The author's words, never to be taken for Bosco's.
    let from = units(&text);
    let does = clip(&change.does, 400);
    text.push_str(&does);
    let data = (from, units(&does));
    let head = text.clone();
    let read = |files: &Option<assistant_core::extension::Files>| {
        let files = files.as_ref()?;
        assistant_core::extension::read(&proposed.id, files).ok()
    };
    let (manifest, old) = (read(&proposed.files), read(&proposed.old));
    // Its files no longer read: what it may do is unknown, and so is not approved from here.
    let mut whole = proposed.files.is_none() || manifest.is_some();
    // A return of data changes nothing of what it may do.
    if let Some(manifest) = manifest.as_ref().filter(|_| proposed.aside.is_none()) {
        let models = |persona: &str| engine.persona_model(persona);
        let mut abilities =
            assistant_core::extension::abilities(manifest, &proposed.tools, &models);
        if let Some(old) = &old {
            let rights = assistant_core::extension::rights;
            let had = rights(old, &proposed.old_tools);
            let has = rights(manifest, &proposed.tools);
            let (more, less) = assistant_core::extension::changed_meetings(old, manifest);
            let apart = |all: &[String], from: &[String], also: Vec<String>| -> Vec<String> {
                all.iter()
                    .filter(|right| !from.contains(right))
                    .cloned()
                    .chain(also)
                    .map(|right| visible(&right))
                    .collect()
            };
            let added = apart(&has, &had, more);
            if added.is_empty() {
                text.push_str("\n\nAucun droit ajouté par ce changement.");
            } else {
                text.push_str(&format!(
                    "\n\n⚠️ Ce changement lui permet en plus de : {}.",
                    added.join(" ; ")
                ));
            }
            let dropped = apart(&had, &has, less);
            if !dropped.is_empty() {
                text.push_str(&format!("\nElle ne pourra plus : {}.", dropped.join(" ; ")));
            }
            abilities.splice(
                0..0,
                assistant_core::extension::renamed_meetings(old, manifest),
            );
            let files = |files: &Option<assistant_core::extension::Files>| {
                files.clone().unwrap_or_default()
            };
            if let Some(warning) = assistant_core::extension::changed_program(
                (old, &files(&proposed.old)),
                (manifest, &files(&proposed.files)),
            ) {
                abilities.insert(0, warning);
            }
        }
        text.push_str("\n\nCe qu’elle peut faire :");
        for ability in abilities {
            let mark = if ability.warn { "⚠️" } else { "•" };
            text.push_str(&format!("\n{mark} {}", visible(&ability.text)));
        }
    }
    let evidence = &proposed.evidence;
    if let Some(data) = &evidence.data {
        text.push_str(&format!("\n\n{} :", visible(&data.title)));
        for change in &data.changes {
            let mark = if change.warn { "⚠️" } else { "•" };
            text.push_str(&format!("\n{mark} {}", visible(&change.text)));
            for row in &change.rows {
                text.push_str(&format!("\n    {}", visible(row)));
            }
        }
    }
    if !evidence.missing_secrets.is_empty() {
        text.push_str(&format!(
            "\n⚠️ Il lui faudra le secret « {} », à écrire dans Administration › Secrets.",
            visible(&evidence.missing_secrets.join(" », « "))
        ));
    }
    if !evidence.withheld.is_empty() {
        text.push_str(&format!(
            "\n⚠️ Essayée avec vos données sans joindre {}, que vous n’avez pas encore approuvé.",
            visible(&evidence.withheld.join(", "))
        ));
    }
    if evidence.made_up && evidence.tried {
        text.push_str("\n⚠️ Une partie des données déjà lues a été saisie par le Coordinateur, pas lue dans un fichier.");
    }
    for came in &evidence.rehearsals {
        text.push_str(&format!("\n\n{}", visible(came)));
    }
    for total in &evidence.totals {
        text.push_str(&format!(
            "\n\nÀ comparer avec ce que vous savez : {}",
            visible(total)
        ));
    }
    let deadline = deadline_text(&card.expires_at, zone);
    let there = if proposed.aside.is_some() {
        "La carte est aussi dans Bosco."
    } else {
        "Ses écrans et son code sont dans Bosco."
    };
    let end = format!("\n\n{there} Répondez avant {deadline}.");
    whole &= units(&text) + units(&end) <= CHUNK && units(&change.does) == units(&does);
    let text = if whole {
        text + &end
    } else {
        format!(
            "{head}\n\nCe qu’il faut lire avant de répondre ne tient pas dans un message : lisez la carte dans Bosco, sur Aujourd’hui, et répondez-y avant {deadline}. D’ici, vous pouvez seulement refuser."
        )
    };
    Ok(AskMessage {
        text,
        data,
        list: None,
        approvable: whole,
    })
}

/// The words of a card's option. An extension's options are fixed words of the engine.
fn option_text(card: &CardItem, option: &str) -> String {
    use assistant_engine::extensions::{APPROVE_ERASE, APPROVE_TRIED};
    if !of_extension(card) {
        return button_text(option);
    }
    let several = card.options.len() > 1;
    let removal = card.options.iter().any(|option| option == APPROVE_ERASE);
    match option {
        APPROVE_TRIED => "Approuver, avec les données déjà lues",
        APPROVE_ERASE => "Retirer et effacer ses données",
        _ if removal => "Retirer, garder ses données de côté",
        _ if several => "Approuver, sans les données déjà lues",
        _ => "Approuver",
    }
    .to_owned()
}

/// The pending cards of extensions, and of the `ask` steps whose workflow may write to him,
/// oldest deadline first.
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
        .filter(|card| match card.subject {
            CardSubject::Step { .. } => card.request["telegram"] == true,
            CardSubject::Change { .. } => of_extension(card),
        })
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
    let mut text = match &card.subject {
        CardSubject::Step {
            node_id,
            iteration: 0,
            ..
        } => format!(
            "Une exécution attend votre choix (étape {}).",
            clip(node_id, 60)
        ),
        CardSubject::Step {
            node_id, iteration, ..
        } => format!(
            "Une exécution attend votre choix (étape {}, itération {}).",
            clip(node_id, 60),
            iteration
        ),
        CardSubject::Change { .. } => "Une exécution attend votre choix.".to_owned(),
    };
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
                "text": option_text(card, option),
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
    use crate::telegram::STATE_FILE;
    use crate::telegram::tests::test_inner;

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

    // Given an extension proposed with a figure the owner can check, that reads a site and his files
    // When its card is written for Telegram
    // Then he reads what it is, the author's sentence as a quotation, what it may do in Bosco's own
    //   words and the figure, and each button says which data it starts with; no code is in it
    #[tokio::test]
    async fn an_extension_is_answered_from_telegram() {
        use assistant_engine::extensions::{APPROVE_ERASE, APPROVE_TRIED, NewExtension};
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path().join("e.db")).unwrap();
        let toml = "id = \"budget\"\ntitle = \"Budget\"\napi = 1\n[reach]\nfetch = [\"https://taux.example\"]\n[views.page]\nplace = \"bar\"\n[tools.load]\nlabel = \"Importer\"\ndescription = \"Lit un relevé.\"\ninput = { file = \"file\" }\nlabels = { file = \"Relevé\" }\n";
        let program = "def page():\n    pass\ndef load(file):\n    pass\n";
        let new = NewExtension {
            id: "budget".into(),
            title: "Budget".into(),
            files: Some(
                [("extension.toml", toml), ("main.py", program)]
                    .map(|(n, t)| (n.to_owned(), t.to_owned()))
                    .into(),
            ),
            tools: Default::default(),
            trial: None,
            sentence: "Suit vos dépenses par mois.".into(),
            evidence: assistant_api::extension::Evidence {
                totals: vec!["Novembre : 12,50 €".into()],
                ..Default::default()
            },
            options: vec![
                APPROVE_TRIED.into(),
                assistant_engine::cards::APPROVE.into(),
            ],
            aside: None,
            prepared_on: None,
            conversation: None,
        };
        engine
            .propose_extension(new.clone())
            .await
            .unwrap()
            .unwrap();
        let card = pending_asks(&engine).unwrap().remove(0);
        let message = format_extension(&engine, &card, OwnerZone::default().get()).unwrap();
        assert_eq!(quoted(&message), "Suit vos dépenses par mois.");
        for part in [
            "Nouvelle extension « Budget »",
            "⚠️ Elle reçoit vos fichiers",
            "Lit taux.example.",
            "Novembre : 12,50 €",
        ] {
            assert!(message.text.contains(part), "{part}: {}", message.text);
        }
        assert!(!message.text.contains("def "));
        let words = |card: &CardItem| -> Vec<String> {
            ask_keyboard(card, true)
                .iter()
                .flatten()
                .map(|b| b["text"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(
            words(&card),
            [
                "Approuver, avec les données déjà lues",
                "Approuver, sans les données déjà lues",
                "Refuser"
            ]
        );
        // What becomes of his data, with the rows that go: all of it, or no approval from here.
        let going = |rows: usize| NewExtension {
            options: vec![assistant_engine::cards::APPROVE.into()],
            evidence: assistant_api::extension::Evidence {
                data: Some(assistant_api::extension::DataEffect {
                    title: "Ce que cette version change dans vos données".into(),
                    changes: vec![assistant_api::extension::DataChange {
                        text: "« line » : 1 ligne retirée.".into(),
                        rows: vec!["label : Loyer\u{202e}".repeat(rows)],
                        warn: true,
                    }],
                    digest: None,
                }),
                ..Default::default()
            },
            ..new.clone()
        };
        for (rows, fits) in [(1, true), (300, false)] {
            engine
                .propose_extension(going(rows))
                .await
                .unwrap()
                .unwrap();
            let card = pending_asks(&engine).unwrap().remove(0);
            let message = format_extension(&engine, &card, OwnerZone::default().get()).unwrap();
            assert_eq!(message.approvable, fits, "{}", message.text);
            let said = "Ce que cette version change dans vos données :\n⚠️ « line » : 1 ligne retirée.\n    label : Loyer⟨U+202E⟩";
            assert_eq!(message.text.contains(said), fits, "{}", message.text);
        }
        // Eighty sites do not fit a message: he reads none of them here, and approves none.
        let sites: Vec<String> = (0..80)
            .map(|n| format!("\"https://{}-{n}.example\"", "site".repeat(10)))
            .collect();
        let mut wide = new.clone();
        wide.files.as_mut().unwrap().insert(
            "extension.toml".into(),
            toml.replace("\"https://taux.example\"", &sites.join(", ")),
        );
        engine.propose_extension(wide).await.unwrap().unwrap();
        let card = pending_asks(&engine).unwrap().remove(0);
        let message = format_extension(&engine, &card, OwnerZone::default().get()).unwrap();
        assert!(!message.approvable && message.text.contains("ne tient pas dans un message"));
        assert!(!message.text.contains("site-1"), "{}", message.text);
        let body = ask_body(
            &card,
            &message,
            &Target {
                chat_id: 1,
                topic: None,
            },
        );
        let left = body["reply_markup"]["inline_keyboard"].as_array().unwrap();
        assert_eq!((left.len(), &left[0][0]["text"]), (1, &json!("Refuser")));
        // Nor by the button of an older message, or one made by hand.
        let mut inner = test_inner(dir.path().join(STATE_FILE));
        inner.api = "http://127.0.0.1:9".into();
        let inner = Arc::new(inner);
        assert!(inner.engine.set(engine.clone()).is_ok());
        /// A home whose data always follows, so that only the button can hold the approval.
        struct Follows;
        impl assistant_engine::ports::extensions::Prepared for Follows {
            fn commit(self: Box<Self>) {}
        }
        impl assistant_engine::ports::extensions::ExtensionHost for Follows {
            fn prepare(
                &self,
                _: assistant_engine::ports::extensions::Approval,
            ) -> assistant_engine::ports::extensions::PreparedFuture<'_> {
                Box::pin(async { Ok(Box::new(Follows) as Box<_>) })
            }
        }
        engine.set_extensions(Arc::new(Follows));
        let state = async |choice: &str| {
            let data = format!("ask:{}:{choice}", card.id);
            let callback = json!({"id": "q", "from": {"id": 7, "is_bot": false},
                "message": {"message_id": 1, "chat": {"id": 7}}, "data": data});
            inner.handle_callback(&callback).await.unwrap();
            engine.card(&card.id).unwrap().unwrap().state
        };
        assert_eq!(state("0").await, "pending");
        assert_eq!(state("r").await, "refused");

        let gone = NewExtension {
            files: None,
            options: vec!["approve".into(), APPROVE_ERASE.into()],
            ..new
        };
        engine.propose_extension(gone).await.unwrap().unwrap();
        let card = pending_asks(&engine).unwrap().remove(0);
        assert_eq!(
            words(&card),
            [
                "Retirer, garder ses données de côté",
                "Retirer et effacer ses données",
                "Refuser"
            ]
        );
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

    // Given two extensions waiting for his answer, one of which cannot be read
    // When the cards are announced
    // Then the other is sent, and the unreadable one is not held as sent
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unreadable_card_does_not_hold_back_the_others() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(json!({"ok": true, "result": {"message_id": 1}})),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("e.db");
        let engine = Engine::open(database.clone()).unwrap();
        for id in ["budget", "stock"] {
            let toml = format!("id = \"{id}\"\ntitle = \"T\"\napi = 1\n");
            let files = [("extension.toml", toml), ("main.py", String::new())];
            let new = assistant_engine::extensions::NewExtension {
                id: id.into(),
                title: "T".into(),
                files: Some(files.map(|(n, t)| (n.to_owned(), t)).into()),
                tools: Default::default(),
                trial: None,
                sentence: "Suit.".into(),
                evidence: Default::default(),
                options: vec![assistant_engine::cards::APPROVE.into()],
                aside: None,
                prepared_on: None,
                conversation: None,
            };
            engine.propose_extension(new).await.unwrap().unwrap();
        }
        rusqlite::Connection::open(database)
            .unwrap()
            .execute(
                "UPDATE extension_proposal SET sentence=CAST(x'ff' AS TEXT) WHERE id='budget'",
                [],
            )
            .unwrap();
        let mut inner = test_inner(dir.path().join(STATE_FILE));
        inner.api = server.uri();
        assert!(inner.engine.set(engine).is_ok());
        let inner = Arc::new(inner);
        inner.send_due().await;
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        assert_eq!(inner.load().unwrap().asks_sent.len(), 1);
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
