//! An outside agent's permission questions on the owner's phone, beside the page.

use super::*;

const FAKE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/acp_agent.py");

fn command(text: &str) -> Value {
    // A call of its own per question, short enough to be a call id.
    let id: String = text.chars().take(20).collect();
    json!({"toolCall": {"toolCallId": format!("t-{id}"), "title": "Run", "kind": "execute",
           "rawInput": {"command": text}}})
}

/// A host whose Coordinator may entrust a work to an agent that asks `questions`, its
/// delegation allowed on his phone: the work runs and the questions wait.
async fn working(questions: Value) -> (FakeBot, Host, assistant::telegram::TelegramChannel) {
    working_within(questions, None).await
}

/// [`working`], each question waiting `limit` instead of a card's deadline.
async fn working_within(
    questions: Value,
    limit: Option<Duration>,
) -> (FakeBot, Host, assistant::telegram::TelegramChannel) {
    work("ask", questions, limit, false).await
}

async fn working_as(
    scenario: &str,
    questions: Value,
) -> (FakeBot, Host, assistant::telegram::TelegramChannel) {
    work(scenario, questions, None, false).await
}

async fn work(
    scenario: &str,
    questions: Value,
    limit: Option<Duration>,
    held: bool,
) -> (FakeBot, Host, assistant::telegram::TelegramChannel) {
    let (bot, host) = opened().await;
    let file = json!({"agents": [{
        "id": "helper", "name": "Helper", "command": ["python3", FAKE, scenario],
        "folder": host._root.path(), "env": {"TOKEN": "{env:HOME}"},
    }]});
    std::fs::write(
        host.dirs.config_dir.join("acp-agents.json"),
        file.to_string(),
    )
    .unwrap();
    std::fs::write(host._root.path().join("ask.json"), questions.to_string()).unwrap();
    if held {
        std::fs::write(host._root.path().join("hold"), "").unwrap();
    }
    let mut edit = edit_of(&host.definition_of("coordinator").await);
    edit["agents"] = json!(["helper"]);
    host.save("coordinator", &edit).await;
    let host = host.restart().await;
    if let Some(limit) = limit {
        host.personas.set_agent_ask_limit(limit);
    }
    let channel = host.channel(&bot);
    let text = r#"call agent_delegate {"agent": "helper", "goal": "Range", "title": "Shelf"}"#;
    say(
        &bot,
        &channel,
        update(10, OWNER_ID, OWNER_ID, "private", text),
    )
    .await;
    let delegation = card(&bot).await;
    say(&bot, &channel, delegation.press(11, "o")).await;
    (bot, host, channel)
}

/// The cards of the agent's questions, once there are `count`.
async fn asked(
    bot: &FakeBot,
    channel: &assistant::telegram::TelegramChannel,
    count: usize,
) -> Vec<Card> {
    for _ in 0..400 {
        channel.poll_once().await.unwrap();
        let cards: Vec<Card> = cards(bot)
            .await
            .into_iter()
            .filter(|card| card.text().starts_with("L’agent"))
            .collect();
        if cards.len() >= count {
            return cards;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no card: {:?}", bot.send_bodies().await);
}

async fn on_the_page(host: &Host) -> Value {
    let summary = json_body(host.read("/api/v1/agent-asks").await).await;
    summary["asks"][0].clone()
}

async fn page_answers(host: &Host, ask: &Value, allow: bool) -> StatusCode {
    let path = format!("/api/v1/agent-asks/{}/answer", ask["id"].as_str().unwrap());
    let body = json!({"task_id": ask["task_id"], "allow": allow});
    host.owner("POST", &path, &body).await.status()
}

/// What the agent says it was answered, once its task ended.
async fn got(host: &Host) -> String {
    for _ in 0..400 {
        let board = json_body(host.read("/api/v1/tasks?category=agent").await).await;
        let task = &board["items"][0];
        if task["state"] != "running" {
            let path = format!("/api/v1/tasks/{}", task["id"].as_str().unwrap());
            let task = json_body(host.read(&path).await).await;
            return task["result"]["answer"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_owned();
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the work never ended");
}

/// The text the card of `card` was last rewritten with.
async fn rewritten(bot: &FakeBot, card: &Card) -> String {
    for _ in 0..200 {
        let edit = calls(bot, "/editMessageText")
            .await
            .into_iter()
            .rfind(|edit| edit["message_id"] == json!(card.id));
        if let Some(edit) = edit {
            assert_eq!(edit["reply_markup"], json!({"inline_keyboard": []}));
            return edit["text"].as_str().unwrap().to_owned();
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the card was never rewritten");
}

async fn last_toast(bot: &FakeBot) -> String {
    toasts(bot).await.pop().unwrap_or_default()
}

// Given an agent with two questions waiting at once
// When the owner presses « Refuser » on one, then « Autoriser une fois » on the other
// Then each question has its own card in his private chat, one press answers it once, and a
//   stranger's press does nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_answers_its_own_question_once() {
    let (bot, host, channel) = working(json!([command("ls one"), command("ls two")])).await;
    let mut asked = asked(&bot, &channel, 2).await;
    asked.sort_by_key(|card| !card.text().contains("ls one"));
    for card in &asked {
        assert_eq!(card.body["chat_id"], json!(OWNER_ID));
        assert_eq!(card.buttons(), ["Autoriser une fois", "Refuser"]);
        assert!(card.data("o").len() <= 64);
        assert!(card.text().contains("tâche « Shelf »"), "{}", card.text());
        assert!(
            card.text().contains("Sans réponse avant"),
            "{}",
            card.text()
        );
    }
    assert!(
        asked[0].text().contains("Commande :\nls one"),
        "{}",
        asked[0].text()
    );
    say(
        &bot,
        &channel,
        press(20, 999, &asked[0], &asked[0].data("o")),
    )
    .await;
    say(&bot, &channel, asked[1].press(21, "r")).await;
    assert_eq!(last_toast(&bot).await, "❌ Refusé.");
    say(&bot, &channel, asked[0].press(22, "o")).await;
    assert!(
        rewritten(&bot, &asked[0])
            .await
            .ends_with("✅ Vous avez autorisé une fois.")
    );
    assert!(rewritten(&bot, &asked[1]).await.ends_with("❌ Refusé."));
    say(&bot, &channel, asked[0].press(23, "r")).await;
    assert!(
        last_toast(&bot)
            .await
            .starts_with("Cette demande n’attend plus")
    );
    // The agent is answered in the order he pressed.
    assert_eq!(got(&host).await, "q2=r q1=a");
    host.personas.close().await;
}

// Given a question on both
// When it is answered on one then on the other, either way, or on both at once
// Then the first answer alone counts and the other side is told
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_page_and_the_phone_share_one_answer() {
    for first in ["page", "phone", "both"] {
        let (bot, host, channel) = working(json!([command("ls")])).await;
        let card = asked(&bot, &channel, 1).await.remove(0);
        let ask = on_the_page(&host).await;
        match first {
            "page" => {
                assert_eq!(page_answers(&host, &ask, false).await, StatusCode::OK);
                assert!(rewritten(&bot, &card).await.ends_with("❌ Refusé."));
                say(&bot, &channel, card.press(20, "o")).await;
                assert!(
                    last_toast(&bot)
                        .await
                        .starts_with("Cette demande n’attend plus")
                );
                assert_eq!(got(&host).await, "q1=r");
            }
            "phone" => {
                say(&bot, &channel, card.press(20, "o")).await;
                assert_eq!(page_answers(&host, &ask, false).await, StatusCode::CONFLICT);
                assert_eq!(got(&host).await, "q1=a");
            }
            _ => {
                let (status, ()) = tokio::join!(
                    page_answers(&host, &ask, false),
                    say(&bot, &channel, card.press(20, "o"))
                );
                let got = got(&host).await;
                let said = rewritten(&bot, &card).await;
                if status == StatusCode::OK {
                    assert_eq!(got, "q1=r");
                    assert!(said.contains("Refusé"), "{said}");
                } else {
                    assert_eq!(got, "q1=a");
                    assert!(said.contains("autorisé"), "{said}");
                }
            }
        }
        host.personas.close().await;
    }
}

// Given a call too long, or holding a secret or a hidden character, or with no single
// `allow_once`
// When its card is sent
// Then the phone can only refuse it, says why, and never shows the secret
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_phone_only_refuses_what_it_cannot_show_as_it_is() {
    let home = std::env::var("HOME").unwrap();
    let always = json!({"toolCall": {"toolCallId": "t", "title": "Run", "rawInput": {}},
        "options": [{"optionId": "A", "name": "Always", "kind": "allow_always"}]});
    for (question, why, on_page) in [
        (command(&"x".repeat(9000)), "ne tient pas en entier", true),
        (
            command(&format!("cat {home}/a")),
            "un secret, masqué ici",
            true,
        ),
        (command("ls \u{202e}a"), "caractères cachés", true),
        (always, "vous pouvez seulement refuser", false),
    ] {
        let (bot, host, channel) = working(json!([question])).await;
        let card = asked(&bot, &channel, 1).await.remove(0);
        assert_eq!(card.buttons(), ["Refuser"], "{why}");
        assert!(card.text().contains(why), "{why}: {}", card.text());
        assert!(!card.text().contains(&home), "{}", card.text());
        assert!(card.text().encode_utf16().count() <= 4096);
        assert_eq!(on_the_page(&host).await["can_allow"], on_page, "{why}");
        // A forged approval is no press.
        say(&bot, &channel, card.press(20, "o")).await;
        assert!(
            last_toast(&bot)
                .await
                .starts_with("Ce bouton ne répond pas")
        );
        say(&bot, &channel, card.press(21, "r")).await;
        rewritten(&bot, &card).await;
        host.personas.close().await;
    }
}

// Given a card waiting
// When its deadline passes, then another is withdrawn with its run
// Then each is rewritten with no button, and a late press grants nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_card_is_rewritten_at_its_deadline_and_when_its_run_ends() {
    for way in ["deadline", "stopped"] {
        let limit = (way == "deadline").then(|| Duration::from_millis(1500));
        let (bot, host, channel) = working_within(json!([command("ls")]), limit).await;
        let card = asked(&bot, &channel, 1).await.remove(0);
        if way == "stopped" {
            host.personas.stop_agent_works().await;
        }
        let said = rewritten(&bot, &card).await;
        let expected = if way == "deadline" {
            "Sans réponse à temps : refusé."
        } else {
            "l’agent ne l’attend plus."
        };
        assert!(said.ends_with(expected), "{way}: {said}");
        say(&bot, &channel, card.press(20, "o")).await;
        assert!(
            last_toast(&bot)
                .await
                .starts_with("Cette demande n’attend plus")
        );
        host.personas.close().await;
    }
}

// Given an agent's question on its way to his phone
// When the connection drops under the card, or Telegram refuses it for good
// Then a dropped card is sent again after a pause, and a refused one is not
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_card_the_network_lost_is_sent_again_and_a_refused_one_is_not() {
    for (cut, cards_expected) in [(true, 2), (false, 1)] {
        let (bot, host, channel) = holding(json!([command("ls")])).await;
        if cut {
            bot.cuts_send("L’agent").await;
        } else {
            bot.refuses_send("L’agent").await;
        }
        let channel = channel.with_retry_pause(Duration::from_millis(50));
        ask_now(&host);
        polled(&bot, &channel, cards_expected).await;
        assert_eq!(agent_cards(&bot).await.len(), cards_expected, "cut: {cut}");
        host.personas.close().await;
    }
}

// Given a Telegram that keeps failing under an agent's card
// When the outcome is unknown each time, or it asks to wait an hour
// Then three cards at most are tried, and the hour is waited
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_is_not_sent_without_end() {
    let failed = json!({"ok": false, "error_code": 500, "description": "Internal Server Error"});
    let wait = json!({"ok": false, "error_code": 429, "description": "Too Many Requests",
                      "parameters": {"retry_after": 3600}});
    for (status, answer, cards_expected) in [(500, failed, 3), (429, wait, 1)] {
        let (bot, host, channel) = holding(json!([command("ls")])).await;
        bot.breaks_send("L’agent")
            .respond_with(ResponseTemplate::new(status).set_body_json(answer))
            .with_priority(1)
            .mount(&bot.server)
            .await;
        let channel = channel.with_retry_pause(Duration::from_millis(50));
        ask_now(&host);
        polled(&bot, &channel, cards_expected).await;
        assert_eq!(agent_cards(&bot).await.len(), cards_expected, "{status}");
        host.personas.close().await;
    }
}

/// Polls until `count` agent's cards were tried, then for several pauses more.
async fn polled(bot: &FakeBot, channel: &assistant::telegram::TelegramChannel, count: usize) {
    for _ in 0..400 {
        channel.poll_once().await.unwrap();
        if agent_cards(bot).await.len() >= count {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        channel.poll_once().await.unwrap();
    }
}

/// Every `sendMessage` of an agent's card, the failed ones too.
async fn agent_cards(bot: &FakeBot) -> Vec<Value> {
    bot.send_bodies()
        .await
        .into_iter()
        .filter(|body| body["text"].as_str().unwrap().starts_with("L’agent"))
        .collect()
}

/// [`working`], the agent holding its question until [`ask_now`].
async fn holding(questions: Value) -> (FakeBot, Host, assistant::telegram::TelegramChannel) {
    work("ask", questions, None, true).await
}

fn ask_now(host: &Host) {
    std::fs::remove_file(host._root.path().join("hold")).unwrap();
}

// Given a channel running as in `bosco serve`, and a Bot API that makes the card wait
// When the channel is stopped while the card is being sent
// Then the card still arrives, sent by no poll but the background sender, and the page's answer
//   rewrites it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_background_sender_never_leaves_a_card_halfway() {
    let (bot, host, _) = holding(json!([command("ls")])).await;
    bot.throttled.lock().unwrap().push_back(1);
    let before = bot.send_bodies().await.len();
    let running = tokio::spawn(host.channel(&bot).run());
    ask_now(&host);
    for _ in 0..400 {
        if bot.send_bodies().await.len() > before {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        bot.send_bodies().await.len(),
        before + 1,
        "the refused attempt"
    );
    running.abort();
    for _ in 0..300 {
        if bot.send_bodies().await.len() > before + 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let mut card = card(&bot).await;
    // The refused attempt got no message id.
    card.id -= 1;
    assert!(card.text().starts_with("L’agent"), "{}", card.text());
    let ask = on_the_page(&host).await;
    assert_eq!(page_answers(&host, &ask, false).await, StatusCode::OK);
    assert!(rewritten(&bot, &card).await.ends_with("❌ Refusé."));
    host.personas.close().await;
}

// Given a Bot API that refuses every card
// When the agent asks
// Then the page still shows the question and its answer reaches the agent
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failing_telegram_leaves_the_page_answering() {
    let (bot, host, channel) = holding(json!([command("ls")])).await;
    // Longer than a sender waits: it gives up at once.
    bot.throttled.lock().unwrap().extend([3600; 20]);
    let before = bot.send_bodies().await.len();
    ask_now(&host);
    for _ in 0..400 {
        channel.poll_once().await.unwrap();
        if bot.send_bodies().await.len() > before {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(bot.send_bodies().await.len() > before, "no card was tried");
    let ask = on_the_page(&host).await;
    assert_eq!(page_answers(&host, &ask, true).await, StatusCode::OK);
    assert_eq!(got(&host).await, "q1=a");
    host.personas.close().await;
}

// Given a card waiting in the private chat
// When the settings give the channel another private chat
// Then the question is sent there, where one press answers it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_private_chat_gets_the_waiting_question() {
    let (bot, host, former) = working(json!([command("ls")])).await;
    let first = asked(&bot, &former, 1).await.remove(0);
    let other = 5151;
    let mut file = forum_file();
    file["owner_user_id"] = json!(other);
    file["chat_id"] = json!(other);
    host.telegram_file(&file);
    let mut channel = host.channel(&bot);
    channel.succeed(&former);
    let cards = asked(&bot, &channel, 2).await;
    let moved = cards.iter().find(|card| card.id != first.id).unwrap();
    assert_eq!(moved.body["chat_id"], json!(other));
    say(&bot, &channel, press(30, other, moved, &moved.data("o"))).await;
    assert_eq!(got(&host).await, "q1=a");
    host.personas.close().await;
}

// Given a card waiting
// When the agent changes what the call does
// Then the card is rewritten as refused and the page no longer shows the question
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_call_settles_the_card_too() {
    let (bot, host, channel) = working_as("ask-changes", json!([command("ls")])).await;
    let card = asked(&bot, &channel, 1).await.remove(0);
    for step in ["retitle", "change"] {
        std::fs::write(host._root.path().join(step), "").unwrap();
    }
    let said = rewritten(&bot, &card).await;
    assert!(
        said.ends_with("l’appel a changé pendant l’attente."),
        "{said}"
    );
    assert_eq!(on_the_page(&host).await, Value::Null);
    assert_eq!(got(&host).await, "q1=r");
    host.personas.close().await;
}
