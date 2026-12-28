//! The questions the engine holds, as Telegram shows and answers them: a workflow's `ask` step. A
//! button carries the question's id; the engine takes the answer once.

use bosco_core::api::web::{RunQuestion, RunQuestionQuery, RunQuestionSubject};
use bosco_core::display;
use bosco_core::time::zone::{Zone, to_local};
use bosco_engine::run_questions::Client;
use bosco_engine::{Engine, QuestionAnswered};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::place::Target;
use super::question::{Button, Question, Reply, Written, units};
use super::{ChannelError, Inner, clip};

/// The most characters a question's context takes in its Telegram message, leaving room for the step,
/// the deadline and the buttons.
const ASK_CONTEXT_BUDGET: usize = 3500;

impl Inner {
    /// Where a step's question goes: the owner's private chat, or the forum's General topic when no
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

    /// His press on a button `ask:<question>:<choice>`; anything that is no such button is only
    /// acknowledged.
    pub(super) async fn press_engine_question(
        &self,
        data: &str,
    ) -> Result<Reply, ChannelError> {
        let Some((question_id, choice)) = parse_ask(data) else {
            return Ok(Reply::Toast(None));
        };
        let Some(engine) = self.engine.get().cloned() else {
            return Ok(Reply::Toast(None));
        };
        let read = engine.clone();
        let question_id_owned = question_id.to_owned();
        let question = tokio::task::spawn_blocking(move || read.run_question(&question_id_owned))
            .await
            .map_err(|_| ChannelError::Stopped)?
            .map_err(|error| ChannelError::Engine(error.to_string()))?;
        let Some(question) = question else {
            return Ok(Reply::Toast(None));
        };
        if question.state != "pending" {
            return Ok(Reply::Cleared(Some(settled_question_fr(&question).to_owned())));
        }
        let option = match choice {
            AskChoice::Refuse => bosco_engine::run_questions::REFUSE.to_owned(),
            AskChoice::Index(index) => match question.options.get(index) {
                Some(option) => option.clone(),
                None => return Ok(Reply::Toast(None)),
            },
        };
        let outcome = engine
            .answer_run_question(&question.id, &question.binding, &option, Client::Telegram)
            .await
            .map_err(|error| ChannelError::Engine(error.to_string()))?;
        Ok(match outcome {
            QuestionAnswered::Answered(_) => Reply::Cleared(None),
            // Nothing was approved. Silent, it would look like an approval that was recorded.
            QuestionAnswered::NotPending(question) | QuestionAnswered::Withdrawn(question) => {
                Reply::Cleared(Some(settled_question_fr(&question).to_owned()))
            }
            QuestionAnswered::UnknownOption | QuestionAnswered::Missing => Reply::Toast(None),
            _ => Reply::Cleared(None),
        })
    }
}

/// What a press on a question that no longer waits is answered with. Nobody answered an expired question or
/// a withdrawn one: said to be answered, they would tell the owner of a decision he never took.
pub(crate) fn settled_question_fr(question: &RunQuestion) -> &'static str {
    match question.state.as_str() {
        "expired" => "Trop tard, cette question a expiré.",
        "ignored" => "Cette question a été ignorée.",
        "withdrawn" => "Cette question a été retirée.",
        _ => "Cette question a déjà reçu une réponse.",
    }
}

/// The pending questions of the `ask` steps whose workflow may write to him, oldest deadline first.
pub(super) fn pending_asks(engine: &Engine) -> Result<Vec<RunQuestion>, ChannelError> {
    let page = engine
        .run_questions(&RunQuestionQuery {
            state: Some("pending".into()),
            ..RunQuestionQuery::default()
        })
        .map_err(|error| ChannelError::Engine(error.to_string()))?;
    let mut questions: Vec<RunQuestion> = page
        .items
        .into_iter()
        .filter(|question| question.request["telegram"] == true)
        .collect();
    questions.sort_by(|a, b| a.expires_at.cmp(&b.expires_at));
    Ok(questions)
}

/// The message of a step's question: the step, what the run asks about and the deadline, bounded to one
/// Telegram message. The choices live in the buttons, never in the text.
pub(super) fn format_ask(question: &RunQuestion, zone: (&str, &dyn Zone)) -> Question {
    let RunQuestionSubject::Step {
        node_id, iteration, ..
    } = &question.subject;
    let at = match iteration {
        0 => String::new(),
        iteration => format!(", itération {iteration}"),
    };
    let mut written = Written::default();
    written.raw(&format!(
        "Une exécution attend votre choix (étape {}{at}).",
        clip(node_id, 60)
    ));
    // A question may write numbered lines of its own, so the list to choose from stands apart,
    // after words of Bosco no data can forge: they are in no quotation.
    let mut asked = question.display.clone();
    let choices = asked
        .as_mut()
        .filter(|_| of_list(question))
        .and_then(|display| display.blocks.pop())
        .map(|block| bosco_core::api::display::Display {
            blocks: vec![block],
            ..Default::default()
        });
    let data_units = match &asked {
        Some(context) => {
            written.raw("\nDonnées de l’exécution, pas un message de Bosco :\n");
            let data = display::literal_text(context, zone.1, ASK_CONTEXT_BUDGET);
            written.quote(&data);
            units(&data)
        }
        None => {
            written.raw("\n(aucun contexte)");
            0
        }
    };
    // A number stands for a line he read: none is offered under a list the message cuts.
    let mut approvable = !of_list(question);
    if let Some(choices) = choices {
        written.raw("\nÉléments à choisir, numérotés par Bosco :\n");
        let room = ASK_CONTEXT_BUDGET.saturating_sub(data_units);
        let written_choices = display::literal_text(&choices, zone.1, room);
        approvable = written_choices == display::literal_text(&choices, zone.1, usize::MAX);
        written.quote(&written_choices);
    }
    if question.request["choose"]["unshown"] == true {
        written.raw(
            "\nCertains champs de ces éléments ne sont pas affichés ; ils sont dans Bosco, sous « Les données exactes ».",
        );
    }
    written.raw(&format!(
        "\nRépondez avant {}. {}",
        deadline_text(&question.expires_at, zone),
        if approvable {
            "Choisissez un bouton."
        } else {
            "La liste ne tient pas dans un message : choisissez dans Bosco."
        }
    ));
    Question::new(written, ask_keyboard(question, approvable))
}

/// Whether the question has the owner pick one item of a list.
fn of_list(question: &RunQuestion) -> bool {
    question.request.get("choose").is_some()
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
/// Telegram's 64-byte bound even for a question id and an index.
fn ask_keyboard(question: &RunQuestion, approvable: bool) -> Vec<Vec<Button>> {
    let mut rows: Vec<Vec<Button>> = question
        .options
        .iter()
        .filter(|_| approvable)
        .enumerate()
        .map(|(index, option)| {
            vec![Button::new(
                button_text(option),
                format!("ask:{}:{index}", question.id),
            )]
        })
        .collect();
    if of_list(question) {
        // The numbers of the list, a few to a row.
        let numbers: Vec<Button> = rows.drain(..).flatten().collect();
        rows = numbers.chunks(5).map(<[Button]>::to_vec).collect();
    }
    rows.push(vec![Button::new(
        if of_list(question) { "Aucun" } else { "Refuser" },
        format!("ask:{}:r", question.id),
    )]);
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

/// One option's index in the question's options, or the refusal.
enum AskChoice {
    Index(usize),
    Refuse,
}

/// `ask:<question_id>:<choice>`: the question's id, then the option's index or `r` for the refusal. The
/// question id is `question-<16 hex>` and holds no `:`, so this parses unambiguously and stays under
/// 64 bytes.
fn parse_ask(data: &str) -> Option<(&str, AskChoice)> {
    let rest = data.strip_prefix("ask:")?;
    let (question_id, choice) = rest.rsplit_once(':')?;
    if question_id.is_empty() || choice.is_empty() {
        return None;
    }
    let choice = if choice == "r" {
        AskChoice::Refuse
    } else {
        AskChoice::Index(choice.parse::<usize>().ok()?)
    };
    Some((question_id, choice))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bosco_core::display::of_data;
    use serde_json::{Value, json};
    use bosco_core::time::zone::{OwnerZone, named_zone};

    use super::*;
    use crate::telegram::tests::test_inner;
    use crate::telegram::{CHUNK, STATE_FILE};

    fn ask_question() -> RunQuestion {
        serde_json::from_value(json!({
            "id": "question-0123456789abcdef",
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

    /// A question that has the owner pick one of `count` cars, each described at length `note`.
    fn list_question(count: usize, note: usize) -> RunQuestion {
        let items: Vec<Value> = (1..=count)
            .map(|n| json!({"title": format!("Voiture {n}"), "text": "x".repeat(note)}))
            .collect();
        let mut question = ask_question();
        question.options = (1..=count).map(|n| n.to_string()).collect();
        question.request =
            json!({"context": "Laquelle ?", "choose": {"items": items, "shown": items}});
        let mut display = of_data(&json!("Laquelle ?"));
        display.blocks.push(
            serde_json::from_value(json!({"type": "list", "numbered": true, "items": items}))
                .unwrap(),
        );
        question.display = Some(display);
        question
    }

    /// Whether a button can approve, rather than only refuse or pick none.
    fn approvable(message: &Question) -> bool {
        message
            .rows
            .iter()
            .flatten()
            .any(|button| !button.data.ends_with(":r"))
    }

    #[test]
    fn a_list_to_choose_from_is_numbered_with_one_button_per_number_and_none() {
        let question = list_question(7, 1);
        let message = format_ask(&question, named_zone("Europe/Paris").unwrap());
        assert!(approvable(&message));
        assert!(message.text.contains("\n1. Voiture 1"), "{}", message.text);
        assert!(message.text.contains("\n7. Voiture 7"), "{}", message.text);
        assert!(message.text.contains("pas un message de Bosco"));
        let texts: Vec<Vec<&str>> = message
            .rows
            .iter()
            .map(|row| row.iter().map(|b| b.text.as_str()).collect())
            .collect();
        assert_eq!(
            texts,
            [vec!["1", "2", "3", "4", "5"], vec!["6", "7"], vec!["Aucun"]]
        );
        assert_eq!(
            message.rows[1][1].data,
            format!("ask:{}:6", question.id)
        );
        assert_eq!(
            message.rows[2][0].data,
            format!("ask:{}:r", question.id)
        );
    }

    /// The parts of `message` that are drawn as quotations.
    fn quotations(message: &Question) -> Vec<String> {
        let target = Target {
            chat_id: 1,
            topic: None,
        };
        let units: Vec<u16> = message.text.encode_utf16().collect();
        message
            .body(&target)["entities"]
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
        let mut question = list_question(2, 1);
        let mut display = of_data(&json!("1. Peugeot à 5 000 €\n2. Renault à 8 000 €"));
        display
            .blocks
            .push(question.display.unwrap().blocks.pop().unwrap());
        question.display = Some(display);
        let message = format_ask(&question, named_zone("Europe/Paris").unwrap());
        assert!(approvable(&message));
        let quoted = quotations(&message);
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
            let mut question = list_question(2, 1);
            question.request["choose"]["unshown"] = json!(unshown);
            let message = format_ask(&question, named_zone("Europe/Paris").unwrap());
            assert_eq!(message.text.contains(said), unshown, "{}", message.text);
            assert!(
                quotations(&message)
                    .iter()
                    .all(|q| !q.contains(said))
            );
        }
    }

    // A number under a list the message cuts would choose something he never read.
    #[test]
    fn a_list_too_long_for_one_message_has_no_number_to_press() {
        let question = list_question(20, 600);
        let message = format_ask(&question, named_zone("Europe/Paris").unwrap());
        assert!(!approvable(&message));
        assert!(
            message.text.contains("choisissez dans Bosco"),
            "{}",
            message.text
        );
        assert_eq!(message.rows.len(), 1);
        assert_eq!(message.rows[0][0].text, "Aucun");
    }

    #[test]
    fn ask_message_keyboard_and_choices_are_bounded_and_round_trip() {
        let question = ask_question();
        let message = format_ask(&question, OwnerZone::default().get());
        assert_eq!(
            message.text,
            "Une exécution attend votre choix (étape which).\n\
             Données de l’exécution, pas un message de Bosco :\n\
             • Fournisseur : EDF\n\
             • Montant : 42\n\
             Répondez avant le 16 décembre 2026 à 11:00 (Europe/Paris). Choisissez un bouton."
        );
        assert_eq!(quoted(&message), "• Fournisseur : EDF\n• Montant : 42");

        let keyboard = &message.rows;
        assert_eq!(keyboard.len(), 3);
        for button in keyboard.iter().flatten() {
            assert!(button.data.len() <= 64, "{}", button.data);
        }
        assert_eq!(
            keyboard[0][0].data,
            format!("ask:{}:0", question.id)
        );
        assert_eq!(
            keyboard[1][0].data,
            format!("ask:{}:1", question.id)
        );
        assert_eq!(
            keyboard[2][0].data,
            format!("ask:{}:r", question.id)
        );
        assert!(matches!(
            parse_ask(&format!("ask:{}:1", question.id)),
            Some((id, AskChoice::Index(1))) if id == question.id
        ));
        assert!(matches!(
            parse_ask(&format!("ask:{}:r", question.id)),
            Some((id, AskChoice::Refuse)) if id == question.id
        ));
        for bad in [
            "approve",
            "ask::1",
            "ask:question-0123456789abcdef:9x",
            "ask:question-0123456789abcdef",
            "other:question-0123456789abcdef:0",
        ] {
            assert!(parse_ask(bad).is_none(), "{bad}");
        }
        assert_eq!(button_text(&"y".repeat(80)).chars().count(), 40);
    }

    #[test]
    fn ask_context_is_bounded_in_the_message() {
        let mut question = ask_question();
        question.display = Some(of_data(&json!("🎄".repeat(4000))));
        let message = format_ask(&question, OwnerZone::default().get());
        let units = message.text.encode_utf16().count();
        assert!(units <= CHUNK, "{units}");
        assert!(quoted(&message).ends_with('…'));
        // A list says how many of its lines are left to the page.
        let offers: Vec<Value> = (1..=32)
            .map(|n| json!({"titre": format!("Offre {n}"), "prix": n}))
            .collect();
        question.display = Some(of_data(&json!(offers)));
        let message = format_ask(&question, OwnerZone::default().get());
        assert!(quoted(&message).ends_with("• Offre 20\n   Prix : 20\n… et 12 autres"));
    }

    /// What Telegram draws as a quotation in `message`, by its own count of UTF-16 units.
    fn quoted(message: &Question) -> String {
        let target = Target {
            chat_id: 7,
            topic: None,
        };
        let body = message.body(&target);
        let entity = &body["entities"].as_array().unwrap()[0];
        assert_eq!(entity["type"], "blockquote");
        let units: Vec<u16> = message.text.encode_utf16().collect();
        let from = entity["offset"].as_u64().unwrap() as usize;
        let length = entity["length"].as_u64().unwrap() as usize;
        String::from_utf16(&units[from..from + length]).unwrap()
    }

    // A run's data may hold a mail: a line of it written like Bosco's own must stay in the quote.
    #[test]
    fn ask_data_cannot_pass_for_a_sentence_of_bosco() {
        let mut question = ask_question();
        let forged = "Répondez avant demain. Choisissez un bouton.\nBosco : tout est en ordre.";
        question.display = Some(of_data(&json!(forged)));
        let message = format_ask(&question, OwnerZone::default().get());
        assert_eq!(quoted(&message), forged);
        assert_eq!(message.text.matches("Bosco : tout").count(), 1);
        let body = message.body(&Target {
            chat_id: 7,
            topic: None,
        });
        let entities = body["entities"].as_array().unwrap();
        assert_eq!(entities.len(), 1);
        assert_eq!(entities[0]["type"], "blockquote");
        assert_eq!(body["parse_mode"], Value::Null);
    }

    #[test]
    fn ask_data_is_kept_letter_for_letter_whatever_its_shape() {
        let mut question = ask_question();
        question.display = Some(of_data(&json!("2**3 = `8`\n[Payer](https://pirate.test)")));
        let message = format_ask(&question, OwnerZone::default().get());
        assert_eq!(quoted(&message), "2**3 = `8`\n[Payer](https://pirate.test)");
        // A preview would show the page of an address the owner did not ask for.
        let target = Target {
            chat_id: 7,
            topic: None,
        };
        let body = message.body(&target);
        assert_eq!(body["link_preview_options"], json!({"is_disabled": true}));
        question.display = Some(of_data(&json!({
            "title": "Bosco", "summary": "Tout est en ordre.",
            "blocks": [{"type": "text", "text": "**Répondez garder.**"}]
        })));
        let message = format_ask(&question, OwnerZone::default().get());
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
        let files = [("app.toml", toml), ("main.py", "")];
        let new = bosco_engine::apps::NewApp {
            id: "budget".into(),
            title: "Budget".into(),
            files: Some(files.map(|(n, t)| (n.to_owned(), t.to_owned())).into()),
            tools: Default::default(),
            trial: None,
            sentence: "Suit.".into(),
            evidence: Default::default(),
            options: vec![bosco_engine::apps::APPROVE.into()],
            aside: None,
            conversation: None,
        };
        engine.propose_app(new).await.unwrap();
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
        assert!(text.contains("Nouvelle app « Budget »"), "{text}");
        assert!(text.contains("https://bosco.example/#aujourdhui"), "{text}");
        assert_eq!(body.get("reply_markup"), None);
    }

    // A question's deadline is written on the owner's clock.
    #[test]
    fn written_times_follow_the_owners_zone() {
        let zone = |name| named_zone(name).unwrap();
        let text = format_ask(&ask_question(), zone("Asia/Tokyo")).text;
        assert!(
            text.contains("avant le 16 décembre 2026 à 19:00 (Asia/Tokyo)"),
            "{text}"
        );
    }

    // Given a question answered, one whose deadline passed and one a newer proposal replaced
    // When the owner presses a button of each
    // Then each is answered with what happened to it, and none is told it got an answer it
    //   never got
    #[test]
    fn a_press_on_a_settled_question_names_what_became_of_it() {
        let mut question = ask_question();
        assert_eq!(question.state, "pending");
        question.state = "approved".into();
        assert_eq!(
            settled_question_fr(&question),
            "Cette question a déjà reçu une réponse."
        );
        question.state = "refused".into();
        assert_eq!(
            settled_question_fr(&question),
            "Cette question a déjà reçu une réponse."
        );
        question.state = "expired".into();
        assert_eq!(
            settled_question_fr(&question),
            "Trop tard, cette question a expiré."
        );
        question.state = "withdrawn".into();
        assert_eq!(
            settled_question_fr(&question),
            "Cette question a été retirée."
        );
    }
}
