//! What a rendez-vous tells the owner: on the page, and on a fake Bot API.

use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::telegram::{test_channel, test_press_silence};

/// The digest, saying « Notez » and the lines it was given.
fn writes(origin: &str, mark: &str, title: &str) -> Files {
    let mut files = veille(origin, mark, false);
    let toml = files.get_mut("extension.toml").unwrap();
    toml.push_str("message = true\n");
    let program = files.get_mut("main.py").unwrap();
    *program = program.replace(
        "\n\ndef page():",
        &format!("\n    return {{\"message\": {{\"title\": \"{title}\", \"text\": \"Notez \" + \",\".join(lines)}}}}\n\ndef page():"),
    );
    files
}

impl Rdv {
    async fn writing() -> Self {
        let rdv = Self::new(false).await;
        rdv.home
            .approve(writes(&rdv.feed.origin, "v2", "Humeur"))
            .await;
        rdv
    }

    fn messages(&self) -> Vec<(String, String)> {
        let notices = self.home.engine.notices(true, None).unwrap();
        notices
            .into_iter()
            .map(|n| (n.label, n.text.unwrap_or_default()))
            .collect()
    }

    /// New lines and a run, at `at`.
    async fn tell(&self, at: &str, lines: &str) {
        self.at(at);
        self.feed.set(Some(lines));
        self.run().await.unwrap();
    }
}

/// The fake Bot API and the channel that sends to it, on the rendez-vous' clock.
async fn bot(
    rdv: &Rdv,
    answers: u16,
) -> (
    MockServer,
    Box<dyn Fn() -> std::pin::Pin<Box<dyn Future<Output = ()>>>>,
) {
    let server = MockServer::start().await;
    let body = if answers == 200 {
        json!({"ok": true, "result": {}})
    } else {
        json!({"ok": false, "error_code": answers, "description": "no"})
    };
    Mock::given(method("POST"))
        .and(path("/bott/sendMessage"))
        .respond_with(ResponseTemplate::new(answers).set_body_json(body))
        .mount(&server)
        .await;
    let clock = Arc::clone(&rdv.clock);
    let send = test_channel(
        rdv.home.engine.clone(),
        &server.uri(),
        rdv.home.dirs.data_dir.join("telegram-state.json"),
        Arc::new(move || *clock.0.lock().unwrap()),
    )
    .await;
    (server, send)
}

async fn received(server: &MockServer) -> Vec<Value> {
    let requests = server.received_requests().await.unwrap();
    requests
        .iter()
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect()
}

// Given a rendez-vous that begins to write to him
// When its card is written
// Then one sentence says so with when and how often, and it counts as a new right
#[tokio::test]
async fn the_card_says_that_it_may_write_and_a_version_that_begins_to_has_a_new_right() {
    let origin = "http://127.0.0.1:1";
    let read = |files: Files| assistant_core::extension::read("garden", &files).unwrap();
    let (before, after) = (
        read(veille(origin, "v1", false)),
        read(writes(origin, "v2", "Humeur")),
    );
    let said = assistant_core::extension::abilities(&after, &Pins::new(), &|_| None);
    let said: Vec<&str> = said
        .iter()
        .filter(|a| a.about == "message")
        .map(|a| a.text.as_str())
        .collect();
    assert_eq!(
        said,
        [
            "Peut vous écrire quand « Veille du matin » passe (chaque jour à 07:30) : au plus un message par passage, et 2 par heure pour toute l’extension. Sur Aujourd’hui, et sur Telegram s’il est configuré, hors des heures calmes."
        ]
    );
    let rights = |m| assistant_core::extension::rights(m, &Pins::new());
    let right = "vous écrire quand « Veille du matin » passe".to_owned();
    assert!(!rights(&before).contains(&right) && rights(&after).contains(&right));
}

// Given a rendez-vous that writes
// When it runs, runs with nothing new, is run paused by « Lancer maintenant », then tried as a draft
// Then he has one message, and the paused run published without writing
#[tokio::test]
async fn only_a_run_in_service_writes_and_nothing_new_writes_nothing() {
    let rdv = Rdv::writing().await;
    assert_eq!(rdv.run().await, Ok(Outcome::Published));
    let first = ("Humeur".to_owned(), "Notez alpha,beta".to_owned());
    assert_eq!(rdv.messages(), std::slice::from_ref(&first));
    assert_eq!(rdv.run().await, Ok(Outcome::Nothing));
    assert_eq!(rdv.messages(), std::slice::from_ref(&first));
    rdv.home
        .extensions
        .pause("garden", "digest", true)
        .await
        .unwrap();
    rdv.feed.set(Some("gamma\n"));
    rdv.home.extensions.launch("garden", "digest").unwrap();
    until(|| !rdv.item().running).await;
    assert_eq!(rdv.editions().await.len(), 2);
    assert_eq!(rdv.messages(), std::slice::from_ref(&first));
    let draft = writes(&rdv.feed.origin, "v3", "Essai");
    rdv.home.draft(&draft);
    rdv.feed.set(Some("delta\n"));
    let draft = rdv.home.extensions.draft("garden").unwrap();
    let meeting = draft.manifest.meeting("digest").unwrap().clone();
    let path = rdv.home.extensions.trial(&draft, true).await.unwrap();
    let run = rdv.home.extensions.trial_run(draft, meeting, path).unwrap();
    let mut seen = crate::extensions::meetings::Seen::default();
    let outcome = rdv.home.extensions.run_meeting(&run, None, &mut seen).await;
    assert_eq!(outcome, Ok(Outcome::Published));
    assert!(seen.published.unwrap()["message"]["title"] == "Essai");
    assert_eq!(rdv.messages(), [first]);
}

// Given a stop inside the publication, then one right after it
// When Bosco starts again and takes the runs up
// Then there is neither publication nor message after the first, one of each after the second,
//   and handing over again adds nothing
#[tokio::test]
async fn a_message_and_its_publication_are_kept_together_and_sent_once() {
    let mut rdv = Rdv::writing().await;
    rdv.home.extensions.die(Dies::DuringAfter);
    rdv.run().await.unwrap_err();
    assert!(rdv.editions().await.is_empty() && rdv.messages().is_empty());
    rdv.again();
    rdv.home.extensions.die(Dies::BeforeHandOver);
    rdv.run().await.unwrap();
    assert_eq!((rdv.editions().await.len(), rdv.messages().len()), (1, 0));
    rdv.again();
    Arc::clone(&rdv.home.extensions).take_up_meetings().await;
    Arc::clone(&rdv.home.extensions).take_up_meetings().await;
    assert_eq!((rdv.editions().await.len(), rdv.messages().len()), (1, 1));
}

// Given a title over 80 characters
// When the rendez-vous publishes
// Then nothing is kept and the run says which bound
#[tokio::test]
async fn a_message_out_of_bounds_keeps_nothing() {
    let rdv = Rdv::writing().await;
    rdv.home
        .approve(writes(&rdv.feed.origin, "v3", &"é".repeat(81)))
        .await;
    let outcome = rdv.run().await.unwrap();
    assert!(
        matches!(&outcome, Outcome::Trouble(why) if why.contains("message.title is 1 to 80")),
        "{outcome:?}"
    );
    assert!(rdv.editions().await.is_empty() && rdv.messages().is_empty());
}

// Given a message published at night
// When the channel polls during the quiet hours, then twice after them
// Then it is sent once, after them: Bosco's words, then the extension's in a quotation, without
//   preview, with the button that silences it
#[tokio::test]
async fn telegram_gets_it_once_after_the_quiet_hours_as_a_quotation() {
    let rdv = Rdv::writing().await;
    let (server, send) = bot(&rdv, 200).await;
    rdv.tell("2026-03-02T22:30:00Z", "alpha\n").await;
    send().await;
    assert!(received(&server).await.is_empty());
    rdv.at("2026-03-03T07:30:00Z");
    send().await;
    send().await;
    let sent = received(&server).await;
    assert_eq!(sent.len(), 1);
    let head = "Message de l’extension « Veille » :\n";
    assert_eq!(sent[0]["text"], format!("{head}Humeur\nNotez alpha"));
    assert_eq!(
        sent[0]["entities"],
        json!([{"type": "blockquote", "offset": head.encode_utf16().count(), "length": "Humeur\nNotez alpha".len()}])
    );
    assert_eq!(
        sent[0]["link_preview_options"],
        json!({"is_disabled": true})
    );
    assert_eq!(
        sent[0]["reply_markup"]["inline_keyboard"][0][0]["callback_data"],
        "mute:garden"
    );
}

// Given one extension that writes three times within the hour
// When the channel polls after each
// Then two are sent and the third waits for the next hour
#[tokio::test]
async fn one_extension_sends_at_most_two_messages_an_hour() {
    let rdv = Rdv::writing().await;
    let (server, send) = bot(&rdv, 200).await;
    for (minute, line) in [("00", "a\n"), ("01", "b\n"), ("02", "c\n")] {
        rdv.tell(&format!("2026-03-02T09:{minute}:00Z"), line).await;
        send().await;
    }
    assert_eq!(received(&server).await.len(), 2);
    rdv.at("2026-03-02T10:05:00Z");
    send().await;
    assert_eq!(received(&server).await.len(), 3);
}

// Given a Bot API that refuses
// When the channel polls again and again
// Then it tries five times, the page says it did not leave, and the notice stays
#[tokio::test]
async fn a_message_telegram_refuses_is_tried_a_few_times_and_said_on_the_page() {
    let rdv = Rdv::writing().await;
    let (server, send) = bot(&rdv, 400).await;
    rdv.tell("2026-03-02T09:00:00Z", "a\n").await;
    for _ in 0..8 {
        send().await;
    }
    assert_eq!(received(&server).await.len(), 5);
    let trouble = rdv.item().trouble.unwrap_or_default();
    assert!(
        trouble.contains("n’est pas parti sur Telegram"),
        "{trouble}"
    );
    assert_eq!(rdv.messages().len(), 1);
}

// Given the owner pressed « Ne plus recevoir » under a message
// When a new version is approved and runs
// Then it publishes and writes nothing, until he takes its messages again
#[tokio::test]
async fn silencing_one_extension_survives_a_new_version_and_its_runs_go_on() {
    let rdv = Rdv::writing().await;
    test_press_silence(&rdv.home.engine, "garden").await;
    rdv.home
        .approve(writes(&rdv.feed.origin, "v3", "Humeur"))
        .await;
    assert_eq!(rdv.run().await, Ok(Outcome::Published));
    assert!(rdv.messages().is_empty());
    let detail = |rdv: &Rdv| rdv.home.extensions.detail("garden").unwrap().unwrap();
    assert_eq!(detail(&rdv).silenced, Some(true));
    rdv.home.extensions.silence("garden", false).await.unwrap();
    rdv.tell("2026-03-02T09:00:00Z", "z\n").await;
    assert_eq!(rdv.messages().len(), 1);
}

// Given a home without Telegram, then one set up to tell him things
// When the Coordinator asks where a message reaches him
// Then he learns that and nothing of the settings
#[tokio::test]
async fn the_coordinator_learns_only_whether_telegram_reaches_him() {
    let rdv = Rdv::writing().await;
    let config = &rdv.home.dirs.config_dir;
    let _key = crate::vault::install_test_key(config);
    assert!(!crate::telegram::reaches_him(config));
    fs::write(
        config.join("telegram.json"),
        r#"{"owner_user_id": 7, "chat_id": 7, "notify": {"enabled": true}}"#,
    )
    .unwrap();
    crate::secrets::set(config, "telegram_bot_token", "1:x").unwrap();
    assert!(crate::telegram::reaches_him(config));
}

// Given a draft whose rendez-vous writes
// When the Coordinator tries it
// Then he reads the message, that nothing was sent, and that it would reach the page alone
#[tokio::test]
async fn a_trial_tells_the_message_and_where_it_would_arrive() {
    let rdv = Rdv::writing().await;
    rdv.home.draft(&writes(&rdv.feed.origin, "v3", "Essai"));
    let args = json!({"id": "garden", "call": "digest", "reset": true});
    let said = crate::extensions::tools::attempted(&rdv.home.extensions, args)
        .await
        .unwrap();
    assert!(said.contains("(nothing was sent): Essai /"), "{said}");
    assert!(said.contains("on Aujourd'hui only"), "{said}");
    assert!(rdv.messages().is_empty());
}

// Given a model that stays out of reach, so the same collection is published again
// When the next run finds nothing new
// Then the same message for the same facts is not written again
#[tokio::test]
async fn the_same_message_for_the_same_facts_is_not_written_again() {
    let rdv = Rdv::new(true).await;
    let mut files = writes(&rdv.feed.origin, "v2", "Humeur");
    let toml = files.get_mut("extension.toml").unwrap();
    toml.push_str(
        "[meetings.digest.model]\ninstruction = \"Pick.\"\nanswer = { picked = [\"string\"] }\n",
    );
    rdv.home.approve(files).await;
    rdv.model.then(Reply::Fails);
    rdv.model.then(Reply::Fails);
    rdv.run().await.unwrap();
    let id = rdv.home.engine.notices(true, None).unwrap()[0].id.clone();
    let id = id.trim_start_matches('m').parse().unwrap();
    rdv.home.engine.acknowledge_message(id).await.unwrap();
    rdv.run().await.unwrap();
    assert_eq!(rdv.editions().await.len(), 2);
    assert!(rdv.messages().is_empty());
}

// Given two publications during the night
// When the quiet hours end
// Then one message is sent, the last, and the page says one older one was replaced
#[tokio::test]
async fn a_night_of_messages_makes_one() {
    let rdv = Rdv::writing().await;
    let (server, send) = bot(&rdv, 200).await;
    rdv.tell("2026-03-02T22:00:00Z", "a\n").await;
    send().await;
    rdv.tell("2026-03-03T02:00:00Z", "b\n").await;
    send().await;
    rdv.at("2026-03-03T07:30:00Z");
    send().await;
    let sent = received(&server).await;
    assert_eq!(sent.len(), 1);
    assert!(sent[0]["text"].as_str().unwrap().ends_with("Notez b"));
    let notices = rdv.home.engine.notices(true, None).unwrap();
    assert_eq!((notices.len(), notices[0].occurrences), (1, 2));
}

// Given a message still waiting for the quiet hours to end
// When the home is restored from a backup
// Then it is not sent again: the source home may have sent it since
#[tokio::test]
async fn a_restored_home_sends_none_of_the_messages_that_waited() {
    let rdv = Rdv::writing().await;
    rdv.run().await.unwrap();
    assert_eq!(rdv.home.engine.waiting_messages().unwrap().len(), 1);
    let (server, send) = bot(&rdv, 200).await;
    let engine = &rdv.home.engine;
    let home = assistant_engine::RestoredHome {
        id: "r1".into(),
        backup_ms: 0,
        position: assistant_engine::restored_position(&rdv.home.dirs.engine_db()).unwrap(),
    };
    engine.settle_restored(home, vec![]).await.unwrap();
    rdv.at("2026-03-02T09:00:00Z");
    send().await;
    assert!(received(&server).await.is_empty());
    assert_eq!(rdv.messages().len(), 1);
}
