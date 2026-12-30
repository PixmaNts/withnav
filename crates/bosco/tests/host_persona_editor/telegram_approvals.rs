//! Permission requests answered by buttons on Telegram.

use super::*;

#[path = "telegram_agent_asks.rs"]
mod agents;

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

/// A question as sent: its `sendMessage` body and the message id the fake Bot API gave it.
struct PhoneQuestion {
    body: Value,
    id: usize,
}

async fn questions(bot: &FakeBot) -> Vec<PhoneQuestion> {
    bot.send_bodies()
        .await
        .into_iter()
        .zip(1..)
        .filter(|(body, _)| body["reply_markup"].is_object())
        .map(|(body, id)| PhoneQuestion { body, id })
        .collect()
}

async fn question(bot: &FakeBot) -> PhoneQuestion {
    questions(bot).await.pop().expect("a question")
}

impl PhoneQuestion {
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

/// Update `id`: `from` presses `data` under `question`, in the chat and topic it was sent to.
fn press(id: i64, from: i64, question: &PhoneQuestion, data: &str) -> Value {
    let (message_id, question) = (question.id, &question.body);
    let mut message = json!({"message_id": message_id, "chat": {"id": question["chat_id"]},
                             "text": question["text"]});
    if let Some(topic) = question["message_thread_id"].as_i64() {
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

// One channel for a whole test: its questions are its own, as in `bosco serve`.
async fn say(bot: &FakeBot, channel: &bosco::telegram::TelegramChannel, update: Value) {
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
fn folder(host: &Host) -> std::path::PathBuf {
    let found = host.personas.roster().persona("budget").cloned().unwrap();
    host.personas.workspace(&found)
}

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
        "/api/v1/personas/{persona}/conversations/{thread}/questions/{}",
        waiting.request_id
    );
    let response = host
        .owner(
            "POST",
            &path,
            &json!({"kind": "permission", "decision": "reject"}),
        )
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
async fn the_question_says_the_whole_call_and_one_press_runs_it_once() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let ran = marker(&host, "ran");
    say(&bot, &channel, budget(10, &touch(&ran))).await;
    let asked = question(&bot).await;
    assert_eq!(
        asked.text(),
        format!(
            "Le persona Budget demande à exécuter une commande.\nCommande :\ntouch {}\n\
             Dossier : {}\n\
             Aucune règle ne dit si cet appel est permis : à vous de décider.",
            ran.display(),
            folder(&host).display()
        )
    );
    assert_eq!(asked.buttons(), ["Autoriser une fois", "Refuser"]);
    assert_eq!(asked.body["message_thread_id"], json!(BUDGET));
    for choice in ["o", "a", "r"] {
        assert!(asked.data(choice).len() <= 64);
    }
    assert_eq!(bot.send_bodies().await.len(), 1, "the question alone");
    assert!(!ran.exists());

    say(&bot, &channel, asked.press(11, "o")).await;
    assert!(ran.exists());
    assert_eq!(toasts(&bot).await, ["✅ Autorisé une fois."]);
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
    let asked = question(&bot).await;
    say(&bot, &channel, asked.press(11, "r")).await;
    assert!(!ran.exists());
    assert_eq!(super::telegram_approvals::ran(&host).await, 1);
    let edits = calls(&bot, "/editMessageText").await;
    assert!(edits[0]["text"].as_str().unwrap().ends_with("❌ Refusé."));
    assert_eq!(bot.deliveries().await.pop().unwrap().2, "done");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_pressing_the_question_where_it_stands_answers() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let ran = marker(&host, "ran");
    say(&bot, &channel, budget(10, &touch(&ran))).await;
    let asked = question(&bot).await;
    say(&bot, &channel, press(11, 999, &asked, &asked.data("o"))).await;
    assert!(toasts(&bot).await.is_empty(), "a stranger gets no answer");
    let elsewhere = asked.data("o").replacen(":3:", ":5:", 1);
    say(&bot, &channel, press(12, OWNER_ID, &asked, &elsewhere)).await;
    assert!(!ran.exists());
    assert!(toasts(&bot).await[0].starts_with("Cette demande n’attend plus"));
    // The question still waits for him.
    say(&bot, &channel, asked.press(13, "o")).await;
    assert!(ran.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_opposite_presses_at_once_take_one_answer() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let ran = marker(&host, "ran");
    say(&bot, &channel, budget(10, &touch(&ran))).await;
    let asked = question(&bot).await;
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
async fn a_question_of_a_closed_conversation_runs_nothing() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let ran = marker(&host, "ran");
    say(&bot, &channel, budget(10, &touch(&ran))).await;
    let closed = question(&bot).await;
    say(&bot, &channel, budget(11, "/new")).await;
    let stripped = calls(&bot, "/editMessageReplyMarkup").await;
    assert_eq!(stripped[0]["message_id"], json!(closed.id));
    say(&bot, &channel, closed.press(12, "o")).await;
    assert!(!ran.exists());
    assert!(toasts(&bot).await[0].starts_with("Cette demande n’attend plus"));
}

// Given a question waiting, and Bosco restarted since
// When the owner presses it
// Then the conversation is resumed, the call runs once and its answer comes to the same topic
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_button_of_before_a_restart_answers_and_the_turn_goes_on() {
    let (bot, host) = with_shell().await;
    let ran = marker(&host, "count");
    say(&bot, &host.channel(&bot), budget(10, &count(&ran))).await;
    let before = question(&bot).await;
    let host = host.restart().await;
    let channel = host.channel(&bot);
    say(&bot, &channel, before.press(11, "o")).await;
    assert_eq!(runs(&ran), 1);
    assert_eq!(toasts(&bot).await, ["✅ Autorisé une fois."]);
    let edits = calls(&bot, "/editMessageText").await;
    assert!(
        edits[0]["text"]
            .as_str()
            .unwrap()
            .ends_with("✅ Autorisé une fois.")
    );
    let answer = bot.deliveries().await.pop().unwrap();
    assert_eq!(answer, (FORUM, Some(BUDGET), "done".to_owned()));
    say(&bot, &channel, before.press(12, "o")).await;
    assert_eq!(runs(&ran), 1);
    assert_eq!(
        bot.deliveries().await.len(),
        2,
        "the question, then the answer"
    );
    host.personas.close().await;
}

// Given a question waiting in a forum topic for hours: Telegram then gives of it only the chat, the
//   number and no date
// When the owner presses it
// Then its own conversation is answered, and he is told so though the question cannot be rewritten
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_button_of_hours_ago_in_a_topic_still_answers_there() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let ran = marker(&host, "count");
    say(&bot, &channel, budget(10, &count(&ran))).await;
    let asked = question(&bot).await;
    let mut late = asked.press(11, "o");
    late["callback_query"]["message"] =
        json!({"message_id": asked.id, "chat": {"id": FORUM}, "date": 0});
    say(&bot, &channel, late).await;
    assert_eq!(runs(&ran), 1);
    assert_eq!(toasts(&bot).await, ["✅ Autorisé une fois."]);
    let answer = bot.deliveries().await.pop().unwrap();
    assert_eq!(answer, (FORUM, Some(BUDGET), "done".to_owned()));
}

// Given a question waiting
// When the owner writes instead of pressing, before and after a restart
// Then the message reaches the persona, the request is set aside and a press later runs nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_sets_the_question_aside_and_is_delivered() {
    for restart in [false, true] {
        let (bot, host) = with_shell().await;
        let ran = marker(&host, "ran");
        say(&bot, &host.channel(&bot), budget(10, &touch(&ran))).await;
        let asked = question(&bot).await;
        let host = if restart { host.restart().await } else { host };
        let channel = host.channel(&bot);
        say(&bot, &channel, budget(11, "Laisse tomber")).await;
        assert_eq!(host.asked("Laisse tomber").await, 1);
        assert_eq!(bot.deliveries().await.pop().unwrap().2, "done");
        let stripped = calls(&bot, "/editMessageReplyMarkup").await;
        assert_eq!(
            stripped[0]["message_id"],
            json!(asked.id),
            "restart: {restart}"
        );
        say(&bot, &channel, asked.press(12, "o")).await;
        assert!(!ran.exists(), "restart: {restart}");
        assert!(toasts(&bot).await[0].starts_with("Cette demande n’attend plus"));
        host.personas.close().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn answered_on_the_page_a_press_says_so_and_never_answers_the_next_request() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let (first, second) = (marker(&host, "first"), marker(&host, "second"));
    say(&bot, &channel, budget(10, &touch(&first))).await;
    let old = question(&bot).await;
    answered_on_the_page(&host, "budget").await;
    say(&bot, &channel, old.press(11, "o")).await;
    assert!(!first.exists());

    say(&bot, &channel, budget(12, &touch(&second))).await;
    let new = question(&bot).await;
    say(&bot, &channel, old.press(13, "o")).await;
    assert!(!first.exists() && !second.exists());
    for toast in toasts(&bot).await {
        assert!(toast.starts_with("Cette demande n’attend plus"), "{toast}");
    }
    say(&bot, &channel, new.press(14, "o")).await;
    assert!(second.exists() && !first.exists());
}

// Given a question waiting on Telegram, and the channel running as in `bosco serve`
// When the owner answers on the page
// Then the question loses its buttons and the rest of the turn arrives in the topic, once, after a
//   restart too
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn answered_on_the_page_the_rest_of_the_turn_arrives_on_telegram() {
    let (bot, host) = with_shell().await;
    let ran = marker(&host, "ran");
    say(&bot, &host.channel(&bot), budget(10, &touch(&ran))).await;
    let asked = question(&bot).await;
    let running = tokio::spawn(host.channel(&bot).run());
    answered_on_the_page(&host, "budget").await;
    delivered(&bot, "done").await;
    let stripped = calls(&bot, "/editMessageReplyMarkup").await;
    assert_eq!(stripped.len(), 1);
    assert_eq!(stripped[0]["message_id"], json!(asked.id));
    running.abort();
    let host = host.restart().await;
    host.channel(&bot).poll_once().await.unwrap();
    assert_eq!(
        bot.deliveries().await.len(),
        2,
        "the question, then the answer"
    );
}

/// Waits for the running channel to send `text` in Budget's topic.
async fn delivered(bot: &FakeBot, text: &str) {
    let wanted = (FORUM, Some(BUDGET), text.to_owned());
    eventually::within(Duration::from_secs(10), text, async {
        while !bot.deliveries().await.contains(&wanted) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

/// A reviewer that allows the call once `verdict` is released, quoting the owner's `words`.
struct Held {
    verdict: std::sync::Arc<tokio::sync::Notify>,
    words: String,
}

impl withnav_harness::session::permission_review::PermissionReviewer for Held {
    fn model(&self) -> String {
        "held".into()
    }

    fn review<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
        _: &'a tokio_util::sync::CancellationToken,
    ) -> futures_util::future::BoxFuture<
        'a,
        Result<
            withnav_harness::session::permission_review::ReviewReply,
            withnav_harness::session::permission_review::ReviewFailure,
        >,
    > {
        Box::pin(async {
            self.verdict.notified().await;
            let text = json!({"decision": "allow_once", "conclusion": "Asked.", "basis": "His words.",
                              "consequence": "One file.", "request_quote": self.words});
            Ok(withnav_harness::session::permission_review::ReviewReply {
                text: text.to_string(),
                input_tokens: None,
                output_tokens: None,
            })
        })
    }
}

// Given the automatic review on, as by default, and the channel running
// When a call asks for a permission and the review then allows it
// Then Telegram shows no question, only the answer, well before the follower's idle wait
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_the_review_allows_never_rings() {
    let bot = FakeBot::start().await;
    let judge = support::Judge {
        requested: 0.0,
        read_only: 0.0,
    };
    let host = Host::judged(support::scripted_model_judging(Some(judge)).await).await;
    host.telegram_file(&forum_file());
    host.channel(&bot).poll_once().await.unwrap();
    host.grant_outside().await;
    let ran = marker(&host, "ran");
    let asked = touch(&ran);
    let verdict = std::sync::Arc::new(tokio::sync::Notify::new());
    let reviewer = Held {
        verdict: verdict.clone(),
        words: asked.clone(),
    };
    host.personas
        .service(Persona::Budget)
        .unwrap()
        .install_permission_reviewer(std::sync::Arc::new(reviewer), Duration::from_secs(30));
    let running = tokio::spawn(host.channel(&bot).run());
    bot.queue(vec![budget(10, &asked)]);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(bot.send_bodies().await.len(), 0, "the review still reads");
    verdict.notify_one();
    delivered(&bot, "done").await;
    assert!(ran.exists());
    assert_eq!(bot.send_bodies().await.len(), 1, "the answer alone");
    running.abort();
    host.personas.close().await;
}

// Given a model that comments each call it makes, and one comment before a question
// Then Telegram shows the question with what introduces it, and at the end of a turn its last
//   text alone, even one said while calling a tool
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn comments_made_while_calling_tools_stay_on_the_page() {
    let (bot, host) = opened().await;
    let mut edit = edit_of(&host.definition_of("budget").await);
    set_group(&mut edit, "agentic", false, &["ask"]);
    host.save("budget", &edit).await;
    let read = json!({"path": "absent.md"});
    let question = json!({"question": "Lequel ?"});
    let steps = [
        said_and_called("Je lis.", "read", &read),
        said_and_called("Je relis.", "read", &read),
        support::text("Voilà."),
        said_and_called("Deux comptes existent.", "ask", &question),
        said_and_called("Noté, je vérifie.", "read", &read),
        support::text(""),
    ];
    // One after the other: of the mocks of one priority, the first not used up answers.
    for reply in steps {
        Mock::given(method("POST"))
            .respond_with(reply)
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&host.provider)
            .await;
    }
    say(&bot, &host.channel(&bot), budget(10, "Trie")).await;
    say(&bot, &host.channel(&bot), budget(11, "Et le compte ?")).await;
    say(&bot, &host.channel(&bot), budget(12, "Le second")).await;
    let sent: Vec<String> = bot.deliveries().await.into_iter().map(|d| d.2).collect();
    assert_eq!(
        sent,
        [
            "Voilà.",
            "Deux comptes existent.",
            "Lequel ?\n\nRépondez par un message.",
            "Noté, je vérifie.",
        ]
    );
    host.personas.close().await;
}

/// A model reply that says `text` and calls `tool` in the same breath.
fn said_and_called(text: &str, tool: &str, arguments: &Value) -> ResponseTemplate {
    support::sse(
        json!({"choices": [{"index": 0, "finish_reason": "tool_calls", "delta": {
            "content": text,
            "tool_calls": [{"index": 0, "id": "c1", "type": "function", "function": {
                "name": tool, "arguments": arguments.to_string()}}]
        }}]}),
    )
}

// Given a Bot API that drops the connection under an answer
// When the channel looks again, before and after a restart
// Then the answer, which may have reached him, is not sent again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_that_may_have_arrived_is_not_sent_again() {
    let (bot, host) = opened().await;
    bot.cuts_send("done").await;
    say(&bot, &host.channel(&bot), owners(10, "Bonjour")).await;
    let host = host.restart().await;
    host.channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.send_bodies().await.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_that_cannot_be_read_as_it_is_can_only_be_refused() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let ran = marker(&host, "ran");
    let long = format!("touch {} # {}", ran.display(), "x".repeat(5000));
    // Held whole by the harness (4 KiB), and still more than a message holds.
    let mut longer_than_the_question = format!("touch {} # ", ran.display());
    longer_than_the_question.push_str(&"y".repeat(4000 - longer_than_the_question.len()));
    let hidden = format!("touch {} # \u{202e}fdp.exe", ran.display());
    let invisible = format!("touch {} # a\u{2060}b", ran.display());
    let odd_space = format!("touch {}\u{a0}x", ran.display());
    for (id, (command, why)) in [
        (long, "ne tient pas en entier"),
        (longer_than_the_question, "ne tient pas en entier"),
        (hidden, "⟨U+202E⟩"),
        (invisible, "⟨U+2060⟩"),
        (odd_space, "⟨U+00A0⟩"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = 10 * (id as i64 + 1);
        say(&bot, &channel, budget(id, &bash(&command))).await;
        let asked = question(&bot).await;
        assert_eq!(asked.buttons(), ["Refuser"]);
        assert!(asked.text().contains(why), "{}", asked.text());
        assert!(asked.text().contains("page de Bosco"));
        assert!(!asked.text().contains(['\u{202e}', '\u{2060}']));
        assert!(asked.text().encode_utf16().count() <= 4096);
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
    assert_eq!(
        question(&bot).await.buttons(),
        ["Autoriser une fois", "Refuser"]
    );
    say(&bot, &channel, budget(12, "/new")).await;

    let write = r#"call write {"path": "notes.md", "content": "un\ndeux"}"#;
    say(&bot, &channel, budget(13, write)).await;
    let asked = question(&bot).await;
    assert_eq!(
        asked.buttons(),
        ["Autoriser une fois", "Toujours", "Refuser"]
    );
    for part in [
        "demande à écrire un fichier.",
        "Chemin : notes.md",
        "Contenu :\nun\ndeux",
        "« Toujours » autorisera sans redemander cet outil sur le seul fichier /",
        "pour le persona Budget seulement, dans le dossier /",
    ] {
        assert!(asked.text().contains(part), "{part}: {}", asked.text());
    }
    say(&bot, &channel, asked.press(14, "a")).await;
    let found = host.personas.roster().persona("budget").cloned().unwrap();
    assert!(host.personas.workspace(&found).join("notes.md").exists());
    say(&bot, &channel, budget(15, "/new")).await;
    say(&bot, &channel, budget(16, write)).await;
    assert_eq!(questions(&bot).await.len(), 2, "the rule was saved");
}

// Given a persona that may ask
// When its turn asks with options, and the owner writes his answer
// Then Telegram shows the question and its options, and the written message is what the call
//   returns, across a restart too
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_is_shown_with_its_options_and_answered_by_writing() {
    let (bot, host) = opened().await;
    host.grant_outside().await;
    let mut edit = edit_of(&host.definition_of("budget").await);
    set_group(&mut edit, "agentic", false, &["ask"]);
    host.save("budget", &edit).await;
    let call = r#"call ask {"question": "Lequel ?", "options": [{"label": "Rouge"},
                  {"label": "Vert", "description": "le plus cher"}]}"#;
    say(&bot, &host.channel(&bot), budget(10, call)).await;
    let told = bot.deliveries().await.pop().unwrap().2;
    assert_eq!(
        told,
        "Lequel ?\n\n- Rouge\n- Vert : le plus cher\n\nRépondez par un message."
    );
    assert!(questions(&bot).await.is_empty());
    let host = host.restart().await;
    say(&bot, &host.channel(&bot), budget(11, "Le vert")).await;
    let requests = support::model_requests(&host.provider).await;
    let result = tool_result(requests.last().unwrap());
    assert!(result.contains("Le vert"), "{result}");
    host.personas.close().await;
}

// Given a persona that may ask for a secret, talked to from Telegram, and the page's address
// When its turn asks for one
// Then Telegram links the conversation the request waits in
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_secret_request_on_telegram_links_its_conversation() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    let mut file = forum_file();
    file["web_url"] = json!("https://private.example/");
    host.telegram_file(&file);
    host.channel(&bot).poll_once().await.unwrap();
    let mut edit = edit_of(&host.definition_of("budget").await);
    set_group(&mut edit, "agentic", false, &["request_secret"]);
    host.save("budget", &edit).await;
    let call = r#"call request_secret {"name": "BANK_KEY", "label": "Clé", "reason": "lire"}"#;
    say(&bot, &host.channel(&bot), budget(10, call)).await;
    let told = bot.deliveries().await.pop().unwrap().2;
    assert!(
        told.contains("ici : https://private.example/#conversation/budget/"),
        "{told}"
    );
    host.personas.close().await;
}

// Given a persona that may ask for a secret, talked to from Telegram
// When its turn asks for one, and the owner then writes in Telegram
// Then Telegram only says the request waits in the web interface, and what was written there is
//   not taken for the secret
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_secret_request_is_only_announced_on_telegram() {
    let (bot, host) = opened().await;
    let mut edit = edit_of(&host.definition_of("budget").await);
    set_group(&mut edit, "agentic", false, &["request_secret"]);
    host.save("budget", &edit).await;
    let call = r#"call request_secret {"name": "BANK_KEY", "label": "Clé", "reason": "lire"}"#;
    say(&bot, &host.channel(&bot), budget(10, call)).await;
    assert_eq!(
        bot.deliveries().await.pop().unwrap().2,
        "Une demande de secret vous attend dans la conversation de Budget, dans l’interface web.\nNe l’envoyez pas ici."
    );
    assert!(questions(&bot).await.is_empty());
    say(
        &bot,
        &host.channel(&bot),
        budget(11, "zz9-typed-on-telegram"),
    )
    .await;
    let requests = support::model_requests(&host.provider).await;
    let result = tool_result(requests.last().unwrap());
    assert!(result.contains("no answer"), "{result}");
    let secrets = bosco::secrets::list(&host.dirs.config_dir).unwrap();
    assert!(secrets.iter().all(|s| s.name != "bank_key"));
    host.personas.close().await;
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
async fn a_further_request_gets_a_new_question_and_the_old_one_is_spent() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let ran = marker(&host, "ran");
    model_runs(&host, "Deux fois", &format!("touch {}", ran.display()), 2).await;
    say(&bot, &channel, budget(10, "Deux fois")).await;
    let first = question(&bot).await;
    say(&bot, &channel, first.press(11, "r")).await;
    let second = question(&bot).await;
    assert_eq!(questions(&bot).await.len(), 2);
    assert_ne!(first.data("o"), second.data("o"));
    say(&bot, &channel, first.press(12, "o")).await;
    assert!(!ran.exists(), "the same tool, another request");
    say(&bot, &channel, second.press(13, "o")).await;
    assert!(ran.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_question_leaves_the_other_places_served() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    say(&bot, &channel, budget(10, &touch(&marker(&host, "ran")))).await;
    say(&bot, &channel, owners(11, "Bonjour")).await;
    let delivered = bot.deliveries().await.pop().unwrap();
    assert_eq!(delivered, (OWNER_ID, None, "done".to_owned()));
}

const SECRET: &str = "sk-live-7f3a9c2e1d0b4a68";

/// Starts Budget's conversation from its topic and gives it the secret `API_KEY`.
async fn keeps_a_secret(bot: &FakeBot, host: &Host, channel: &bosco::telegram::TelegramChannel) {
    use withnav_client_api::secrets::SecretSubmission;
    say(bot, channel, budget(10, "Bonjour")).await;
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
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stored_secret_is_hidden_on_the_question() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    keeps_a_secret(&bot, &host, &channel).await;
    model_runs(&host, "Avec la cle", &format!("echo {SECRET}"), 1).await;
    say(&bot, &channel, budget(11, "Avec la cle")).await;
    let asked = question(&bot).await;
    assert!(!asked.text().contains(SECRET), "{}", asked.text());
    assert!(asked.text().contains("API_KEY"), "{}", asked.text());
    // What runs is the secret itself, which the question does not show.
    assert_eq!(asked.buttons(), ["Refuser"]);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_secret_in_the_file_reached_leaves_no_approval_either() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    keeps_a_secret(&bot, &host, &channel).await;
    let outside = folder(&host).parent().unwrap().join(SECRET);
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, folder(&host).join("lien")).unwrap();
    let call = r#"call write {"path": "lien/note.md", "content": "un"}"#;
    say(&bot, &channel, budget(11, call)).await;
    let asked = question(&bot).await;
    assert!(!asked.text().contains(SECRET), "{}", asked.text());
    assert!(asked.text().contains("Fichier visé"), "{}", asked.text());
    assert_eq!(asked.buttons(), ["Refuser"]);
}

/// A command that writes one more line in `path` each time it runs.
fn count(path: &std::path::Path) -> String {
    bash(&format!("echo x >> {}", path.display()))
}

fn runs(path: &std::path::Path) -> usize {
    std::fs::read_to_string(path).map_or(0, |text| text.lines().count())
}

/// The texts of `question`'s `pre` blocks.
fn blocks(question: &PhoneQuestion) -> Vec<String> {
    let units: Vec<u16> = question.text().encode_utf16().collect();
    let number = |value: &Value| value.as_u64().unwrap() as usize;
    question.body["entities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entity| entity["type"] == "pre")
        .map(|entity| {
            let from = number(&entity["offset"]);
            String::from_utf16(&units[from..from + number(&entity["length"])]).unwrap()
        })
        .collect()
}

/// The channel that takes over once the settings hold `file`.
fn saved(
    host: &Host,
    bot: &FakeBot,
    former: &bosco::telegram::TelegramChannel,
    file: &Value,
) -> bosco::telegram::TelegramChannel {
    host.telegram_file(file);
    let mut next = host.channel(bot);
    next.succeed(former);
    next
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pressed_twice_or_both_ways_at_once_a_call_runs_once() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let ran = marker(&host, "count");
    say(&bot, &channel, budget(10, &count(&ran))).await;
    let asked = question(&bot).await;
    bot.queue(vec![asked.press(11, "o"), asked.press(12, "o")]);
    channel.poll_once().await.unwrap();
    say(&bot, &channel, asked.press(13, "o")).await;
    assert_eq!(runs(&ran), 1);
    say(&bot, &channel, budget(14, "/new")).await;
    say(&bot, &channel, budget(15, &count(&ran))).await;
    let asked = question(&bot).await;
    bot.queue(vec![asked.press(16, "o"), asked.press(17, "r")]);
    channel.poll_once().await.unwrap();
    assert!(runs(&ran) <= 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_does_not_answer_once_its_place_left_the_settings() {
    let mut moved = forum_file();
    moved["forum"]["topics"]["3"] = json!("shopper");
    let mut removed = forum_file();
    removed["forum"]["topics"]
        .as_object_mut()
        .unwrap()
        .remove("3");
    let mut forumless = forum_file();
    forumless.as_object_mut().unwrap().remove("forum");
    for file in [moved, removed, forumless] {
        let (bot, host) = with_shell().await;
        let channel = host.channel(&bot);
        let ran = marker(&host, "count");
        say(&bot, &channel, budget(10, &count(&ran))).await;
        let asked = question(&bot).await;
        let next = saved(&host, &bot, &channel, &file);
        say(&bot, &next, asked.press(11, "o")).await;
        assert_eq!(runs(&ran), 0, "{file}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_is_shown_to_the_letter_with_its_folder() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let command = "cat <<'FIN'\n  deux  espaces\n\tune tabulation\nFIN";
    model_runs(&host, "Plusieurs lignes", command, 1).await;
    say(&bot, &channel, budget(10, "Plusieurs lignes")).await;
    let asked = question(&bot).await;
    assert_eq!(blocks(&asked), [command]);
    let found = host.personas.roster().persona("budget").cloned().unwrap();
    let folder = host.personas.workspace(&found);
    assert_eq!(
        asked.text(),
        format!(
            "Le persona Budget demande à exécuter une commande.\nCommande :\n{command}\n\
             Dossier : {}\nAucune règle ne dit si cet appel est permis : à vous de décider.",
            folder.display()
        )
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_arguments_of_a_tool_keep_their_types() {
    let bot = FakeBot::start().await;
    let server = fixture(&[support::SEARCH]).await;
    let declared = support::declaration(&server);
    let host = Host::with_provider(support::scripted_model().await, Some(declared)).await;
    host.telegram_file(&forum_file());
    host.channel(&bot).poll_once().await.unwrap();
    let mut edit = edit_of(&host.definition_of("budget").await);
    edit["mcp"] = json!([{"server": "searxng", "tools": [support::SEARCH]}]);
    host.save("budget", &edit).await;
    host.ready().await;
    let channel = host.channel(&bot);
    let call = format!(
        r#"call mcp__searxng__{} {{"query": "true", "deep": true, "in": {{"n": "1", "m": [1, null]}}}}"#,
        support::SEARCH
    );
    say(&bot, &channel, budget(10, &call)).await;
    let asked = question(&bot).await;
    let shown: Value = serde_json::from_str(&blocks(&asked)[0]).expect("typed JSON");
    assert_eq!(
        shown,
        json!({"query": "true", "deep": true, "in": {"n": "1", "m": [1, null]}})
    );
    assert_eq!(
        asked.buttons(),
        ["Autoriser une fois", "Toujours", "Refuser"]
    );
    assert!(
        asked.text().contains(
            "« Toujours » autorisera sans redemander tous les appels à cet outil, pour tous \
             les personas, dans tous les dossiers."
        ),
        "{}",
        asked.text()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_call_says_the_file_it_reaches_and_that_it_leaves_the_folder() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let call = r#"call write {"path": "../dehors.md", "content": "un"}"#;
    say(&bot, &channel, budget(10, call)).await;
    let asked = question(&bot).await;
    let found = host.personas.roster().persona("budget").cloned().unwrap();
    let folder = host.personas.workspace(&found).canonicalize().unwrap();
    let target = folder.parent().unwrap().join("dehors.md");
    for part in [
        format!("Fichier visé : {}", target.display()),
        "⚠️ Hors du dossier du persona.".to_owned(),
    ] {
        assert!(asked.text().contains(&part), "{part}: {}", asked.text());
    }
    assert_eq!(asked.buttons(), ["Autoriser une fois", "Refuser"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rule_that_was_not_saved_is_not_said_saved() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let write = r#"call write {"path": "notes.md", "content": "un"}"#;
    say(&bot, &channel, budget(10, write)).await;
    let asked = question(&bot).await;
    rusqlite::Connection::open(host.dirs.data_dir.join("withnav.db"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no_rule BEFORE INSERT ON permission_rules \
             BEGIN SELECT RAISE(ABORT, 'no'); END",
        )
        .unwrap();
    say(&bot, &channel, asked.press(11, "a")).await;
    let edits = calls(&bot, "/editMessageText").await;
    let said = edits[0]["text"].as_str().unwrap();
    assert!(
        said.ends_with(
            "✅ Autorisé cette fois seulement : la règle « Toujours » n’a pas pu être enregistrée."
        ),
        "{said}"
    );
    let found = host.personas.roster().persona("budget").cloned().unwrap();
    assert!(host.personas.workspace(&found).join("notes.md").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ordinary_answer_keeps_its_indentation() {
    let (bot, host) = opened().await;
    let answer = "    let x = 1;\n    let y = 2;";
    Mock::given(method("POST"))
        .and(wiremock::matchers::body_string_contains("Du code"))
        .respond_with(support::text(answer))
        .with_priority(1)
        .mount(&host.provider)
        .await;
    say(&bot, &host.channel(&bot), owners(10, "Du code")).await;
    assert_eq!(bot.sent().await, [answer]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persona_has_no_sub_agent_that_could_ask_him_anything() {
    let (bot, host) = with_shell().await;
    let mut edit = edit_of(&host.definition_of("budget").await);
    set_group(&mut edit, "agentic", false, &["task"]);
    host.save("budget", &edit).await;
    let channel = host.channel(&bot);
    for (id, agent) in [(10, "build"), (11, "budget"), (12, "mousse")] {
        let call = format!(r#"call task {{"agent": "{agent}", "prompt": "x"}}"#);
        say(&bot, &channel, budget(id, &call)).await;
        let requests = support::model_requests(&host.provider).await;
        let result = tool_result(requests.last().unwrap());
        assert!(result.contains("subagent_error"), "{agent}: {result}");
    }
    assert!(questions(&bot).await.is_empty());
}

// Given the state a previous version wrote while a workflow question was waiting on the owner
// When the channel starts from it
// Then it is refused instead of sending the open question a second time
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_state_with_a_sent_question_is_refused_instead_of_sending_it_again() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&forum_file());
    let now = now_ms();
    let question_id = "question-old-state-sent";
    let db = rusqlite::Connection::open(host.dirs.engine_db()).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
    db.execute(
        "INSERT INTO run_question (id, request_id, run_id, node_id, iteration, binding,
             request, options, state, created_at, expires_at)
         VALUES (?1, 'request-old-state', 'run-old-state', 'confirm', 0, ?2,
             '{\"telegram\":true}', '[\"yes\",\"no\"]', 'pending', ?3, ?4)",
        rusqlite::params![question_id, "b".repeat(64), now - 1000, now + 3_600_000],
    )
    .unwrap();
    let state = host.dirs.data_dir.join("telegram-state.json");
    std::fs::write(
        &state,
        json!({
            "offset": 0,
            "bot": "123456",
            "results_sent": [],
            // The previous state kept the ids it had sent here; the new state keeps `asked`.
            "asks_sent": [question_id],
        })
        .to_string(),
    )
    .unwrap();
    let host = host.restart().await;
    let channel = host.notifying_channel(&bot);
    let result = channel.poll_once().await;
    let sent = bot.deliveries().await;
    assert!(
        sent.is_empty(),
        "the open question was sent again from the old state: {sent:?}"
    );
    match result {
        Err(error) => assert!(error.to_string().contains("asks_sent"), "{error}"),
        Ok(_) => panic!("the old state was accepted instead of being refused"),
    }
    host.personas.close().await;
}

// Given the state a previous version wrote while a permission question's button was waiting
// When the conversation is closed by `/new` after a restart
// Then the old state is refused, never leaving a stale button behind
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_state_with_an_open_permission_is_refused_instead_of_leaving_its_button() {
    let (bot, host) = with_shell().await;
    let channel = host.channel(&bot);
    let ran = marker(&host, "ran");
    say(&bot, &channel, budget(10, &touch(&ran))).await;
    let asked = question(&bot).await;
    let mut state = host.state();
    let asked_state = state["asked"].as_object().unwrap().clone();
    let (key, message_id) = asked_state.iter().next().unwrap();
    let request = key.strip_prefix("perm:forum:topic:3:").unwrap();
    let mut questions = serde_json::Map::new();
    questions.insert(request.to_owned(), message_id.clone());
    // The previous state kept the permission message in the place's thread, not in `asked`.
    state["followed"]["forum:topic:3"]["questions"] = Value::Object(questions);
    state.as_object_mut().unwrap().remove("asked");
    let path = host.dirs.data_dir.join("telegram-state.json");
    std::fs::write(&path, state.to_string()).unwrap();
    let host = host.restart().await;
    let channel = host.channel(&bot);
    bot.queue(vec![budget(11, "/new")]);
    let result = channel.poll_once().await;
    if result.is_ok() {
        let edits = calls(&bot, "/editMessageReplyMarkup").await;
        assert_eq!(edits.len(), 1, "the old button was left behind: {edits:?}");
        assert_eq!(edits[0]["message_id"], json!(asked.id));
    } else {
        let error = result.unwrap_err().to_string();
        assert!(error.contains("questions"), "{error}");
    }
    assert!(!ran.exists());
    host.personas.close().await;
}

// Given Shopper's topic, and a tool its helper Vigie must ask the owner about
// When a message there makes Vigie call it
// Then the question reaches the topic, and one press lets the call leave
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_helpers_question_reaches_telegram_and_is_answered_there() {
    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    let mcp = support::mcp_server().await;
    let host = shopper_with_a_helper(&mcp, 0).await;
    withnav_harness::permission::store::PermissionStore::open(&host.dirs.data_dir)
        .unwrap()
        .add(
            support::SEARCH_WIRE,
            "*",
            Effect::Ask,
            RuleScope::Agent("shopper".into()),
            RuleOrigin::Manual,
        )
        .unwrap();
    let bot = FakeBot::start().await;
    host.telegram_file(&forum_file());
    let channel = host.channel(&bot);
    channel.poll_once().await.unwrap();
    say(&bot, &channel, forum_update(10, OWNER_ID, Some(7), "HELP")).await;
    // The helper asks in the background, after the turn that started it.
    tokio::time::timeout(Duration::from_secs(8), async {
        while questions(&bot).await.is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
            channel.poll_once().await.unwrap();
        }
    })
    .await
    .expect("the helper's question reaches Telegram");
    let asked = question(&bot).await;
    assert_eq!(asked.body["message_thread_id"], json!(7));
    assert!(support::calls(&mcp).await.is_empty());

    say(&bot, &channel, asked.press(11, "o")).await;
    assert_eq!(toasts(&bot).await, ["✅ Autorisé une fois."]);
    tokio::time::timeout(Duration::from_secs(8), async {
        while support::calls(&mcp).await.is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the allowed call leaves");
    host.personas.close().await;
}
