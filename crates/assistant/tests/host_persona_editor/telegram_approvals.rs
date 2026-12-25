//! Permission requests answered by buttons on Telegram.

use super::*;

fn bash(command: &str) -> String {
    format!("call bash {command}")
}

async fn opened() -> (FakeBot, Host) {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&forum_file());
    host.channel(&bot).poll_once().await.unwrap();
    (bot, host)
}

/// A card as sent: its `sendMessage` body and the message id the fake Bot API gave it.
struct Card {
    body: Value,
    id: usize,
}

async fn cards(bot: &FakeBot) -> Vec<Card> {
    bot.send_bodies()
        .await
        .into_iter()
        .zip(1..)
        .filter(|(body, _)| body["reply_markup"].is_object())
        .map(|(body, id)| Card { body, id })
        .collect()
}

async fn card(bot: &FakeBot) -> Card {
    cards(bot).await.pop().expect("a card")
}

impl Card {
    fn text(&self) -> &str {
        self.body["text"].as_str().unwrap()
    }

    fn buttons(&self) -> Vec<String> {
        self.body["reply_markup"]["inline_keyboard"][0]
            .as_array()
            .unwrap()
            .iter()
            .map(|button| button["text"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The data of the button for `choice` (`o`, `a` or `r`), offered or forged.
    fn data(&self, choice: &str) -> String {
        let data = self.body["reply_markup"]["inline_keyboard"][0][0]["callback_data"]
            .as_str()
            .unwrap();
        format!("{}:{choice}", data.rsplit_once(':').unwrap().0)
    }

    /// The owner's press of `choice`.
    fn press(&self, id: i64, choice: &str) -> Value {
        press(id, OWNER_ID, self, &self.data(choice))
    }
}

/// Update `id`: `from` presses `data` under `card`, in the chat and topic it was sent to.
fn press(id: i64, from: i64, card: &Card, data: &str) -> Value {
    let (message_id, card) = (card.id, &card.body);
    let mut message = json!({"message_id": message_id, "chat": {"id": card["chat_id"]},
                             "text": card["text"]});
    if let Some(topic) = card["message_thread_id"].as_i64() {
        message["is_topic_message"] = json!(true);
        message["message_thread_id"] = json!(topic);
    }
    json!({"update_id": id, "callback_query": {"id": format!("q{id}"), "data": data,
           "from": {"id": from, "is_bot": false}, "message": message}})
}

/// The bodies of the calls of `method`.
async fn calls(bot: &FakeBot, method: &str) -> Vec<Value> {
    bot.server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path().ends_with(method))
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect()
}

/// What the presses were answered with, in order; empty for a silent acknowledgement.
async fn toasts(bot: &FakeBot) -> Vec<String> {
    calls(bot, "/answerCallbackQuery")
        .await
        .iter()
        .map(|body| body["text"].as_str().unwrap_or_default().to_owned())
        .collect()
}

/// How many tool results the model has read.
async fn ran(host: &Host) -> usize {
    support::model_requests(&host.provider)
        .await
        .iter()
        .filter(|r| r["messages"].as_array().unwrap().last().unwrap()["role"] == "tool")
        .count()
}

// One channel for a whole test: its cards are its own, as in `bosco serve`.
async fn say(bot: &FakeBot, channel: &assistant::telegram::TelegramChannel, update: Value) {
    bot.queue(vec![update]);
    channel.poll_once().await.unwrap();
}

const BUDGET: i64 = 3;

/// [`opened`] with Budget, the persona of topic 3, granted `bash`.
async fn with_shell() -> (FakeBot, Host) {
    let (bot, host) = opened().await;
    host.grant_outside().await;
    (bot, host)
}

fn budget(id: i64, text: &str) -> Value {
    forum_update(id, OWNER_ID, Some(BUDGET), text)
}

/// The files `touch` would make, under the test's own home.
fn marker(host: &Host, name: &str) -> std::path::PathBuf {
    host._root.path().join(name)
}

fn touch(path: &std::path::Path) -> String {
    bash(&format!("touch {}", path.display()))
}

/// The owner answers the waiting request of the place's conversation on the page.
async fn answered_on_the_page(host: &Host, persona: &str) {
    let thread = host.threads()["forum:topic:3"].1.clone();
    let found = host.personas.roster().persona(persona).cloned().unwrap();
    let service = host.personas.service(&found).unwrap();
    let waiting = service
        .routable_handle(thread.parse().unwrap())
        .await
        .unwrap()
        .status
        .waiting_request()
        .expect("a waiting request");
    let path = format!(
        "/api/v1/personas/{persona}/conversations/{thread}/permissions/{}",
        waiting.request_id
    );
    let response = host
        .owner("POST", &path, &json!({"decision": "reject"}))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    // The refused turn ends by itself.
    for _ in 0..500 {
        let summary = service.session_summary(thread.parse().unwrap()).await;
        if summary.unwrap().actor_state == "idle" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the turn answered on the page never ended");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_card_says_the_whole_call_and_one_press_runs_it_once() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let ran = marker(&host, "ran");
    say(&bot, &channel, budget(10, &touch(&ran))).await;
    let asked = card(&bot).await;
    assert_eq!(
        asked.text(),
        format!(
            "Le persona Budget demande à exécuter une commande.\nCommande : touch {}",
            ran.display()
        )
    );
    assert_eq!(asked.buttons(), ["Autoriser une fois", "Refuser"]);
    assert_eq!(asked.body["message_thread_id"], json!(BUDGET));
    for choice in ["o", "a", "r"] {
        assert!(asked.data(choice).len() <= 64);
    }
    assert_eq!(bot.send_bodies().await.len(), 1, "the card alone");
    assert!(!ran.exists());

    say(&bot, &channel, asked.press(11, "o")).await;
    assert!(ran.exists());
    assert_eq!(toasts(&bot).await, [""]);
    let edits = calls(&bot, "/editMessageText").await;
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0]["message_id"], json!(asked.id));
    assert_eq!(
        edits[0]["text"],
        format!("{}\n\n✅ Autorisé une fois.", asked.text())
    );
    assert_eq!(edits[0]["reply_markup"], json!({"inline_keyboard": []}));
    let answer = bot.deliveries().await.pop().unwrap();
    assert_eq!(answer, (FORUM, Some(BUDGET), "done".to_owned()));

    // Twice: the second press finds nothing, and nothing runs again.
    std::fs::remove_file(&ran).unwrap();
    say(&bot, &channel, asked.press(12, "o")).await;
    assert!(!ran.exists());
    assert!(toasts(&bot).await[1].starts_with("Cette demande n’attend plus"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_runs_nothing_and_the_turn_goes_on() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let ran = marker(&host, "ran");
    say(&bot, &channel, budget(10, &touch(&ran))).await;
    let asked = card(&bot).await;
    say(&bot, &channel, asked.press(11, "r")).await;
    assert!(!ran.exists());
    assert_eq!(super::telegram_approvals::ran(&host).await, 1);
    let edits = calls(&bot, "/editMessageText").await;
    assert!(edits[0]["text"].as_str().unwrap().ends_with("❌ Refusé."));
    assert_eq!(bot.deliveries().await.pop().unwrap().2, "done");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_pressing_the_card_where_it_stands_answers() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let ran = marker(&host, "ran");
    say(&bot, &channel, budget(10, &touch(&ran))).await;
    let asked = card(&bot).await;
    say(&bot, &channel, press(11, 999, &asked, &asked.data("o"))).await;
    assert!(toasts(&bot).await.is_empty(), "a stranger gets no answer");
    let mut elsewhere = asked.press(12, "o");
    elsewhere["callback_query"]["message"]["message_thread_id"] = json!(5);
    say(&bot, &channel, elsewhere).await;
    let mut other = asked.press(13, "o");
    other["callback_query"]["message"]["message_id"] = json!(999);
    say(&bot, &channel, other).await;
    assert!(!ran.exists());
    for toast in toasts(&bot).await {
        assert!(toast.starts_with("Ce bouton ne répond pas"), "{toast}");
    }
    // The card still waits for him.
    say(&bot, &channel, asked.press(14, "o")).await;
    assert!(ran.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_opposite_presses_at_once_take_one_answer() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let ran = marker(&host, "ran");
    say(&bot, &channel, budget(10, &touch(&ran))).await;
    let asked = card(&bot).await;
    bot.queue(vec![asked.press(11, "o"), asked.press(12, "r")]);
    channel.poll_once().await.unwrap();
    assert_eq!(super::telegram_approvals::ran(&host).await, 1);
    assert_eq!(calls(&bot, "/editMessageText").await.len(), 1);
    let said = toasts(&bot).await;
    assert_eq!(said.len(), 2);
    assert_eq!(
        said.iter()
            .filter(|toast| toast.starts_with("Cette demande n’attend plus"))
            .count(),
        1,
        "{said:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_card_of_a_closed_conversation_or_of_before_a_restart_runs_nothing() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let ran = marker(&host, "ran");
    say(&bot, &channel, budget(10, &touch(&ran))).await;
    let closed = card(&bot).await;
    say(&bot, &channel, budget(11, "/new")).await;
    say(&bot, &channel, closed.press(12, "o")).await;
    assert!(!ran.exists());

    say(&bot, &channel, budget(13, &touch(&ran))).await;
    let before = card(&bot).await;
    drop(channel);
    let host = host.restart().await;
    say(&bot, &host.channel(&bot), before.press(14, "o")).await;
    assert!(!ran.exists());
    let said = toasts(&bot).await;
    assert_eq!(said.len(), 2, "{said:?}");
    for toast in said {
        assert!(toast.starts_with("Cette demande n’attend plus"), "{toast}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn answered_on_the_page_a_press_says_so_and_never_answers_the_next_request() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let (first, second) = (marker(&host, "first"), marker(&host, "second"));
    say(&bot, &channel, budget(10, &touch(&first))).await;
    let old = card(&bot).await;
    answered_on_the_page(&host, "budget").await;
    say(&bot, &channel, old.press(11, "o")).await;
    assert!(!first.exists());

    say(&bot, &channel, budget(12, &touch(&second))).await;
    let new = card(&bot).await;
    say(&bot, &channel, old.press(13, "o")).await;
    assert!(!first.exists() && !second.exists());
    for toast in toasts(&bot).await {
        assert!(toast.starts_with("Cette demande n’attend plus"), "{toast}");
    }
    say(&bot, &channel, new.press(14, "o")).await;
    assert!(second.exists() && !first.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_that_cannot_be_read_as_it_is_can_only_be_refused() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let ran = marker(&host, "ran");
    let long = format!("touch {} # {}", ran.display(), "x".repeat(5000));
    // Held whole by the harness (4 KiB), and still more than a message holds.
    let mut longer_than_the_card = format!("touch {} # ", ran.display());
    longer_than_the_card.push_str(&"y".repeat(4000 - longer_than_the_card.len()));
    let hidden = format!("touch {} # \u{202e}fdp.exe", ran.display());
    let invisible = format!("touch {} # a\u{2060}b", ran.display());
    let odd_space = format!("touch {}\u{a0}x", ran.display());
    for (id, (command, why)) in [
        (long, "ne tient pas en entier"),
        (longer_than_the_card, "ne tient pas en entier"),
        (hidden, "⟨U+202E⟩"),
        (invisible, "⟨U+2060⟩"),
        (odd_space, "⟨U+00A0⟩"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = 10 * (id as i64 + 1);
        say(&bot, &channel, budget(id, &bash(&command))).await;
        let asked = card(&bot).await;
        assert_eq!(asked.buttons(), ["Refuser"]);
        assert!(asked.text().contains(why), "{}", asked.text());
        assert!(asked.text().contains("page de Bosco"));
        assert!(!asked.text().contains(['\u{202e}', '\u{2060}']));
        assert!(asked.text().encode_utf16().count() <= 4096);
        say(&bot, &channel, asked.press(id + 1, "o")).await;
        say(&bot, &channel, asked.press(id + 2, "a")).await;
        assert!(!ran.exists(), "a forged approval");
        say(&bot, &channel, asked.press(id + 3, "r")).await;
        say(&bot, &channel, budget(id + 4, "/new")).await;
    }
    assert!(!ran.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn always_is_offered_and_taken_only_where_the_page_offers_it() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let ran = marker(&host, "ran");
    say(&bot, &channel, budget(10, &touch(&ran))).await;
    let once_only = card(&bot).await;
    say(&bot, &channel, once_only.press(11, "a")).await;
    assert!(!ran.exists(), "Always forged for a call allowed once only");
    say(&bot, &channel, budget(12, "/new")).await;

    let write = r#"call write {"path": "notes.md", "content": "un\ndeux"}"#;
    say(&bot, &channel, budget(13, write)).await;
    let asked = card(&bot).await;
    assert_eq!(
        asked.buttons(),
        ["Autoriser une fois", "Toujours", "Refuser"]
    );
    for part in [
        "demande à écrire un fichier.",
        "Chemin : notes.md",
        "Contenu : un\n    deux",
        "« Toujours » enregistre : write",
    ] {
        assert!(asked.text().contains(part), "{part}: {}", asked.text());
    }
    say(&bot, &channel, asked.press(14, "a")).await;
    let found = host.personas.roster().persona("budget").cloned().unwrap();
    assert!(host.personas.workspace(&found).join("notes.md").exists());
    say(&bot, &channel, budget(15, "/new")).await;
    say(&bot, &channel, budget(16, write)).await;
    assert_eq!(cards(&bot).await.len(), 2, "the rule was saved");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_asked_by_the_turn_sends_him_to_the_page() {
    let (bot, host) = opened().await;
    let channel = host.channel(&bot);
    host.grant_outside().await;
    let mut edit = edit_of(&host.definition_of("budget").await);
    set_group(&mut edit, "agentic", false, &["ask"]);
    host.save("budget", &edit).await;
    say(
        &bot,
        &channel,
        budget(10, r#"call ask {"question": "Lequel ?"}"#),
    )
    .await;
    let told = bot.deliveries().await.pop().unwrap().2;
    assert!(told.contains("répondez-y sur la page de Bosco"), "{told}");
    assert!(cards(&bot).await.is_empty());
}

/// The model calls `bash` with `command` for the next `times` requests that hold `said`,
/// whatever Bosco hid from what it read.
async fn model_runs(host: &Host, said: &str, command: &str, times: u64) {
    Mock::given(method("POST"))
        .and(wiremock::matchers::body_string_contains(said))
        .respond_with(support::call_tool("bash", &json!({"command": command})))
        .up_to_n_times(times)
        .with_priority(1)
        .mount(&host.provider)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_further_request_gets_a_new_card_and_the_old_one_is_spent() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let ran = marker(&host, "ran");
    model_runs(&host, "Deux fois", &format!("touch {}", ran.display()), 2).await;
    say(&bot, &channel, budget(10, "Deux fois")).await;
    let first = card(&bot).await;
    say(&bot, &channel, first.press(11, "r")).await;
    let second = card(&bot).await;
    assert_eq!(cards(&bot).await.len(), 2);
    assert_ne!(first.data("o"), second.data("o"));
    say(&bot, &channel, first.press(12, "o")).await;
    assert!(!ran.exists(), "the same tool, another request");
    say(&bot, &channel, second.press(13, "o")).await;
    assert!(ran.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_card_leaves_the_other_places_served() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    say(&bot, &channel, budget(10, &touch(&marker(&host, "ran")))).await;
    say(&bot, &channel, owners(11, "Bonjour")).await;
    let delivered = bot.deliveries().await.pop().unwrap();
    assert_eq!(delivered, (OWNER_ID, None, "done".to_owned()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stored_secret_is_hidden_on_the_card() {
    use withnav_client_api::secrets::SecretSubmission;
    const SECRET: &str = "sk-live-7f3a9c2e1d0b4a68";
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    say(&bot, &channel, budget(10, "Bonjour")).await;
    let thread = host.threads()["forum:topic:3"].1.parse().unwrap();
    let found = host.personas.roster().persona("budget").cloned().unwrap();
    let service = host.personas.service(&found).unwrap();
    let submission = SecretSubmission {
        name: Some("API_KEY".into()),
        value: Some(SECRET.into()),
        ..Default::default()
    };
    service
        .submit_secret(thread, "given", submission)
        .await
        .unwrap();
    for _ in 0..500 {
        if service.session_summary(thread).await.unwrap().actor_state == "idle" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    model_runs(&host, "Avec la cle", &format!("echo {SECRET}"), 1).await;
    say(&bot, &channel, budget(11, "Avec la cle")).await;
    let asked = card(&bot).await;
    assert!(!asked.text().contains(SECRET), "{}", asked.text());
    assert!(asked.text().contains("API_KEY"), "{}", asked.text());
}
