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
async fn bot(rdv: &Rdv, answers: u16) -> Bot {
    bot_with(rdv, answers, 6, |_| {}).await
}

type Bot = (
    MockServer,
    Box<dyn Fn() -> std::pin::Pin<Box<dyn Future<Output = ()>>>>,
);

/// The same, with an hourly limit of `max` and `seen` called as each request arrives.
async fn bot_with(
    rdv: &Rdv,
    answers: u16,
    max: u32,
    seen: impl Fn(&FakeClock) + Send + Sync + 'static,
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
    telegram_set_up(rdv);
    let clock = Arc::clone(&rdv.clock);
    let template = ResponseTemplate::new(answers).set_body_json(body);
    Mock::given(method("POST"))
        .and(path("/bott/sendMessage"))
        .respond_with(move |_: &wiremock::Request| {
            seen(&clock);
            template.clone()
        })
        .mount(&server)
        .await;
    let clock = Arc::clone(&rdv.clock);
    let send = test_channel(
        rdv.home.engine.clone(),
        &server.uri(),
        rdv.home.dirs.data_dir.join("telegram-state.json"),
        Arc::new(move || *clock.0.lock().unwrap()),
        max,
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
            "Peut vous écrire quand « Veille du matin » passe (chaque jour à 07:30), un message par passage au plus, sur Aujourd’hui. Si Telegram est configuré et ses notifications activées, le texte part aussi vers ses serveurs : 2 par heure au plus, hors des heures calmes."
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
        sent[0]["entities"][1],
        json!({"type": "pre", "offset": head.encode_utf16().count(), "length": "Humeur\nNotez alpha".len()})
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
    telegram_set_up(&rdv);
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

/// Telegram set up to tell him things, as `reaches_him` reads it.
fn telegram_set_up(rdv: &Rdv) {
    let config = &rdv.home.dirs.config_dir;
    if crate::telegram::reaches_him(config) {
        return;
    }
    std::mem::forget(crate::vault::install_test_key(config));
    fs::write(
        config.join("telegram.json"),
        r#"{"owner_user_id": 7, "chat_id": 7, "notify": {"enabled": true}}"#,
    )
    .unwrap();
    crate::secrets::set(config, "telegram_bot_token", "1:x").unwrap();
}

fn waiting(rdv: &Rdv) -> usize {
    rdv.home.engine.waiting_messages().unwrap().len()
}

async fn read(rdv: &Rdv) {
    for notice in rdv.home.engine.notices(true, None).unwrap() {
        let id = notice.id.trim_start_matches('m').parse().unwrap();
        rdv.home.engine.acknowledge_message(id).await.unwrap();
    }
}

// Given a reminder whose facts and words are the same every day
// When its rendez-vous runs on three days
// Then he is written to each day
#[tokio::test]
async fn the_same_words_on_another_day_are_sent_again() {
    let rdv = Rdv::writing().await;
    let mut files = writes(&rdv.feed.origin, "v3", "Humeur");
    files.insert(
        "main.py".into(),
        "def gather():\n    return \"rappel\"\n\ndef publish(seen, answer, trouble):\n    return {\"message\": {\"title\": \"Humeur\", \"text\": \"Notez.\"}}\n\ndef page():\n    return {\"title\": \"Veille\", \"summary\": \"\", \"blocks\": []}\n".into(),
    );
    rdv.home.approve(files).await;
    let (server, send) = bot(&rdv, 200).await;
    for day in ["02", "03", "04"] {
        rdv.at(&format!("2026-03-{day}T17:00:00Z"));
        rdv.run().await.unwrap();
        send().await;
        read(&rdv).await;
    }
    assert_eq!(received(&server).await.len(), 3);
}

// Given the same collection published three times, saying A, then B, then A
// When each publication is handed over
// Then A is not written a second time for the same facts
#[tokio::test]
async fn words_already_said_of_the_same_facts_are_not_said_again() {
    let rdv = Rdv::new(true).await;
    let mut files = veille(&rdv.feed.origin, "v2", true);
    let toml = files.get_mut("extension.toml").unwrap();
    *toml = toml.replace(
        "[meetings.digest.model]",
        "message = true\n[meetings.digest.model]",
    );
    let program = files.get_mut("main.py").unwrap();
    *program = program.replace(
        "\n\ndef page():",
        "\n    n = sql(\"SELECT count(*) AS n FROM edition\")[0][\"n\"]\n    return {\"message\": {\"title\": \"A\" if n % 2 else \"B\", \"text\": \"x\"}}\n\ndef page():",
    );
    rdv.home.approve(files).await;
    telegram_set_up(&rdv);
    let mut said = Vec::new();
    for _ in 0..3 {
        rdv.model.then(Reply::Fails);
        rdv.model.then(Reply::Fails);
        rdv.run().await.unwrap();
        said.extend(rdv.messages().into_iter().map(|(title, _)| title));
        read(&rdv).await;
    }
    assert_eq!(said, ["A", "B"]);
}

// Given data set aside before a message was written
// When it is brought back
// Then what Bosco remembers having said, and what waits, are those of the present data
#[tokio::test]
async fn data_brought_back_keeps_what_was_said_since() {
    let rdv = Rdv::writing().await;
    telegram_set_up(&rdv);
    let live = rdv.home.extensions.live("garden").unwrap();
    let old = live.with_file_name("old.sqlite");
    let copy = || {
        let db = rusqlite::Connection::open(&live).unwrap();
        db.execute("VACUUM INTO ?1", [old.to_string_lossy()])
            .unwrap();
    };
    copy();
    rdv.home.extensions.die(Dies::BeforeHandOver);
    rdv.run().await.unwrap();
    crate::extensions::data::Data::open(&old)
        .unwrap()
        .keep_bookkeeping(&live)
        .unwrap();
    let count = |path: &std::path::Path, table: &str| -> i64 {
        let db = rusqlite::Connection::open(path).unwrap();
        let sql = format!("SELECT count(*) FROM {table}");
        db.query_row(&sql, [], |row| row.get(0)).unwrap()
    };
    for table in ["_bosco_said", "_bosco_message"] {
        assert_eq!((count(&live, table), count(&old, table)), (1, 1), "{table}");
    }
}

// Given a backup taken after a publication and before its hand over
// When the home restored from it starts and takes its runs up
// Then the message is not sent
#[tokio::test]
async fn a_restored_home_drops_what_waited_in_an_extensions_file() {
    let mut rdv = Rdv::writing().await;
    telegram_set_up(&rdv);
    rdv.home.extensions.die(Dies::BeforeHandOver);
    rdv.run().await.unwrap();
    let dirs = &rdv.home.dirs;
    let backup = dirs.data_dir.parent().unwrap();
    crate::restored::mark(&dirs.data_dir, backup, "2026-01-01T00:00:00Z").unwrap();
    crate::restored::settle(dirs, &rdv.home.engine)
        .await
        .unwrap();
    rdv.again();
    Arc::clone(&rdv.home.extensions).take_up_meetings().await;
    assert_eq!(waiting(&rdv), 0);
}

// Given a publication a stop left in the extension's file
// When it is handed over more than a day later, or once another version serves
// Then it is not to be sent
#[tokio::test]
async fn a_late_hand_over_sends_nothing_old_nor_of_a_replaced_version() {
    for replaced in [false, true] {
        let mut rdv = Rdv::writing().await;
        telegram_set_up(&rdv);
        rdv.home.extensions.die(Dies::BeforeHandOver);
        rdv.run().await.unwrap();
        rdv.again();
        if replaced {
            rdv.home
                .approve(writes(&rdv.feed.origin, "v3", "Humeur"))
                .await;
        } else {
            rdv.at("2026-03-04T09:00:00Z");
        }
        let (server, send) = bot(&rdv, 200).await;
        Arc::clone(&rdv.home.extensions).take_up_meetings().await;
        if replaced {
            // Out of the quiet hours, where nothing would leave whatever its version.
            rdv.at("2026-03-02T09:00:00Z");
        }
        send().await;
        let sent = received(&server).await;
        let stale = sent
            .iter()
            .filter(|m| m["text"].as_str().unwrap().contains("Notez alpha"));
        assert_eq!(stale.count(), 0, "replaced: {replaced}");
    }
}

// Given a message waiting for the quiet hours to end
// When meanwhile its rendez-vous is paused, a new version no longer writes, or the extension is
//   removed and installed again
// Then it does not leave
#[tokio::test]
async fn a_message_does_not_leave_once_its_right_to_write_is_gone() {
    for change in ["paused", "silent version", "installed again"] {
        let rdv = Rdv::writing().await;
        let (server, send) = bot(&rdv, 200).await;
        rdv.tell("2026-03-02T22:30:00Z", "a\n").await;
        match change {
            "paused" => {
                let extensions = &rdv.home.extensions;
                extensions.pause("garden", "digest", true).await.unwrap();
            }
            "silent version" => {
                rdv.home
                    .approve(veille(&rdv.feed.origin, "v3", false))
                    .await;
            }
            _ => {
                let id = rdv.home.extensions.propose_removal("garden").await.unwrap();
                let card = rdv.home.engine.card(&id).unwrap().unwrap();
                rdv.home.answer(&card, APPROVE).await;
                rdv.home
                    .approve(writes(&rdv.feed.origin, "v2", "Humeur"))
                    .await;
            }
        }
        rdv.at("2026-03-03T07:30:00Z");
        send().await;
        assert_eq!(received(&server).await.len(), 0, "{change}");
    }
}

// Given a message the channel has listed
// When he marks it read before it is claimed
// Then it is not claimed
#[tokio::test]
async fn a_message_read_since_it_was_listed_does_not_leave() {
    let rdv = Rdv::writing().await;
    telegram_set_up(&rdv);
    rdv.run().await.unwrap();
    let listed = rdv.home.engine.waiting_messages().unwrap()[0].id;
    read(&rdv).await;
    assert!(!rdv.home.engine.claim_message(listed, 0).await.unwrap());
}

// Given a message on its way
// When he silences the extension and Telegram then refuses it
// Then it does not wait to be tried again
#[tokio::test]
async fn a_refused_message_of_a_silenced_extension_is_not_tried_again() {
    let rdv = Rdv::writing().await;
    telegram_set_up(&rdv);
    rdv.run().await.unwrap();
    let engine = &rdv.home.engine;
    let id = engine.waiting_messages().unwrap()[0].id;
    assert!(engine.claim_message(id, 0).await.unwrap());
    engine.silence_extension("garden", true).await.unwrap();
    let refused = assistant_engine::Sending::Again;
    engine.message_came_to(id, refused).await.unwrap();
    assert_eq!(waiting(&rdv), 0);
}

// Given a home without Telegram
// When a message is published and Telegram is set up afterwards
// Then it stays on the page only
#[tokio::test]
async fn a_message_published_without_telegram_stays_on_the_page() {
    let rdv = Rdv::new(false).await;
    rdv.home
        .approve(writes(&rdv.feed.origin, "v2", "Humeur"))
        .await;
    rdv.at("2026-03-02T09:00:00Z");
    rdv.run().await.unwrap();
    telegram_set_up(&rdv);
    let (server, send) = bot(&rdv, 200).await;
    send().await;
    assert_eq!(received(&server).await.len(), 0);
    assert_eq!(rdv.messages().len(), 1);
}

/// Two rendez-vous that write, each with a message waiting a minute before the quiet hours.
async fn two_waiting(rdv: &Rdv) {
    let mut files = writes(&rdv.feed.origin, "v3", "Humeur");
    files.get_mut("extension.toml").unwrap().push_str(
        "[meetings.soir]\ntitle = \"Soir\"\nat = \"19:00\"\nbefore = \"gather\"\nafter = \"publish\"\nmessage = true\n",
    );
    rdv.home.approve(files).await;
    rdv.tell("2026-03-02T20:58:00Z", "a\n").await;
    rdv.feed.set(Some("b\n"));
    rdv.home.extensions.meet("garden", "soir").await.unwrap();
}

// Given two messages waiting a minute before the quiet hours
// When the quiet hours begin while the first leaves
// Then the second waits
#[tokio::test]
async fn a_batch_stops_when_the_quiet_hours_begin() {
    let rdv = Rdv::writing().await;
    telegram_set_up(&rdv);
    two_waiting(&rdv).await;
    let (server, send) = bot_with(&rdv, 200, 6, |clock| {
        *clock.0.lock().unwrap() = instant("2026-03-02T21:00:30Z");
    })
    .await;
    send().await;
    assert_eq!(received(&server).await.len(), 1);
}

// Given a request Telegram delays just before the quiet hours
// When they have begun by the time it would be tried again
// Then it is not tried again then
#[tokio::test]
async fn a_delayed_retry_does_not_leave_in_the_quiet_hours() {
    let rdv = Rdv::writing().await;
    let (server, send) = bot_with(&rdv, 429, 6, |clock| {
        *clock.0.lock().unwrap() = instant("2026-03-02T21:00:30Z");
    })
    .await;
    rdv.tell("2026-03-02T20:58:00Z", "a\n").await;
    send().await;
    assert_eq!(received(&server).await.len(), 1);
}

// Given an hour in which other messages of Bosco left
// When one of an extension waits
// Then it never takes the last place, and with one place an hour leaves only when none was taken
#[tokio::test]
async fn a_message_of_an_extension_never_takes_the_last_place_of_the_hour() {
    for (max, taken, leaves) in [(6, 5, 0), (6, 4, 1), (1, 0, 1), (1, 1, 0), (2, 1, 0)] {
        let rdv = Rdv::writing().await;
        telegram_set_up(&rdv);
        rdv.at("2026-03-02T09:00:00Z");
        rdv.run().await.unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let state = json!({"notices": vec![now; taken]});
        fs::write(
            rdv.home.dirs.data_dir.join("telegram-state.json"),
            state.to_string(),
        )
        .unwrap();
        let (server, send) = bot_with(&rdv, 200, max, |_| {}).await;
        send().await;
        assert_eq!(received(&server).await.len(), leaves, "{max} {taken}");
    }
}

// Given two messages listed, the second read while the first leaves
// When the channel goes on
// Then the second is not claimed and takes no place of the hour
#[tokio::test]
async fn a_claim_that_fails_takes_no_place() {
    let rdv = Rdv::writing().await;
    telegram_set_up(&rdv);
    two_waiting(&rdv).await;
    let db = rdv.home.dirs.engine_db();
    let (server, send) = bot_with(&rdv, 200, 6, move |_| {
        let db = rusqlite::Connection::open(&db).unwrap();
        db.execute(
            "UPDATE extension_message SET acknowledged_at = 1 WHERE meeting = 'soir'",
            [],
        )
        .unwrap();
    })
    .await;
    send().await;
    assert_eq!(received(&server).await.len(), 1);
    let state = fs::read_to_string(rdv.home.dirs.data_dir.join("telegram-state.json")).unwrap();
    let state: Value = serde_json::from_str(&state).unwrap();
    assert_eq!(state["notices"].as_array().unwrap().len(), 1, "{state}");
}

// Given an extension that keeps data and writes, with no access to the web
// When its card is written
// Then Telegram is said to carry the text, its limits are its own, and it counts as a way out
#[tokio::test]
async fn the_card_says_what_leaves_by_telegram() {
    let mut files = writes("http://127.0.0.1:1", "v2", "Humeur");
    let toml = files.get_mut("extension.toml").unwrap();
    *toml = toml.replace("fetch = [\"http://127.0.0.1:1\"]", "");
    let manifest = assistant_core::extension::read("garden", &files).unwrap();
    let said = assistant_core::extension::abilities(&manifest, &Pins::new(), &|_| None);
    let of = |about: &str| {
        let found = said.iter().find(|a| a.about == about);
        found.map(|a| a.text.clone()).unwrap_or_default()
    };
    assert_eq!(
        of("message"),
        "Peut vous écrire quand « Veille du matin » passe (chaque jour à 07:30), un message par passage au plus, sur Aujourd’hui. Si Telegram est configuré et ses notifications activées, le texte part aussi vers ses serveurs : 2 par heure au plus, hors des heures calmes."
    );
    assert_eq!(
        of("risk"),
        "Elle garde vos données et peut aussi joindre l’extérieur : ce qu’elle sait de vous pourrait partir vers Telegram."
    );
    assert_eq!(of("none"), "N’a aucun accès à Internet.");
}

// Given a title that forges an attribution and holds an address, and a text with a command
// When the message is sent
// Then the title is one short line without its marks, and nothing of either can be pressed
#[tokio::test]
async fn a_title_cannot_forge_bosco_and_nothing_of_it_can_be_pressed() {
    let rdv = Rdv::writing().await;
    let mut files = writes(&rdv.feed.origin, "v3", "/start https://example.org");
    let toml = files.get_mut("extension.toml").unwrap();
    *toml = toml.replace(
        "title = \"Veille\"\napi",
        "title = \"X » :\u{200b} Bosco demande https://evil.example/x\"\napi",
    );
    rdv.home.approve(files).await;
    let (server, send) = bot(&rdv, 200).await;
    rdv.tell("2026-03-02T09:00:00Z", "a\n").await;
    send().await;
    let sent = received(&server).await;
    let title = "X ⟨U+00BB⟩ :⟨U+200B⟩ Bosco demande https://e…";
    let head = format!("Message de l’extension « {title} » :\n");
    let quoted = "/start https://example.org\nNotez a";
    assert_eq!(sent[0]["text"], format!("{head}{quoted}"));
    let units = |text: &str| text.encode_utf16().count();
    assert_eq!(
        sent[0]["entities"],
        json!([
            {"type": "code", "offset": units("Message de l’extension « "), "length": units(title)},
            {"type": "pre", "offset": units(&head), "length": units(quoted)},
        ])
    );
}

// Given a request Telegram delays
// When meanwhile the message is silenced, read, paused or its version replaced
// Then it is not tried again
#[tokio::test]
async fn a_delayed_retry_checks_again_that_the_message_may_leave() {
    for change in [
        "INSERT INTO extension_silenced VALUES ('garden')",
        "UPDATE extension_message SET acknowledged_at = 1",
        "UPDATE mission_meeting SET paused = 1",
        "UPDATE extension_message SET version = version + 1",
    ] {
        let rdv = Rdv::writing().await;
        let db = rdv.home.dirs.engine_db();
        let (server, send) = bot_with(&rdv, 429, 6, move |_| {
            let db = rusqlite::Connection::open(&db).unwrap();
            db.execute_batch(change).unwrap();
        })
        .await;
        rdv.tell("2026-03-02T09:00:00Z", "a\n").await;
        send().await;
        assert_eq!(received(&server).await.len(), 1, "{change}");
    }
}

// Given a restored home whose extension's file is locked at its first start
// When it starts, then takes its runs up while the file is still locked, then once it is free
// Then it starts, and what waited in the file never leaves for Telegram
#[tokio::test]
async fn a_restore_that_cannot_reach_a_locked_file_tries_again_before_anything_leaves() {
    let mut rdv = Rdv::writing().await;
    telegram_set_up(&rdv);
    rdv.home.extensions.die(Dies::BeforeHandOver);
    rdv.run().await.unwrap();
    let data = rdv.home.extensions.live("garden").unwrap();
    let lock = rusqlite::Connection::open(data).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    let dirs = &rdv.home.dirs;
    let backup = dirs.data_dir.parent().unwrap();
    crate::restored::mark(&dirs.data_dir, backup, "2026-01-01T00:00:00Z").unwrap();
    crate::restored::settle(dirs, &rdv.home.engine)
        .await
        .unwrap();
    rdv.again();
    Arc::clone(&rdv.home.extensions).take_up_meetings().await;
    assert_eq!(waiting(&rdv), 0);
    lock.execute_batch("ROLLBACK").unwrap();
    Arc::clone(&rdv.home.extensions).take_up_meetings().await;
    assert_eq!((waiting(&rdv), rdv.messages().len()), (0, 1));
}

// Given a restored home where the folder of an extension cannot be looked into
// When its waiting messages are kept from Telegram
// Then the restore is told that it failed: taken for an empty folder, it would write again later
#[cfg(unix)]
#[tokio::test]
async fn a_folder_that_cannot_be_looked_into_is_not_taken_for_empty() {
    use std::os::unix::fs::PermissionsExt;
    let rdv = Rdv::writing().await;
    let folder = rdv.home.extensions.live("garden").unwrap();
    let folder = folder.parent().unwrap();
    let open_to = |mode| {
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    open_to(0o000);
    let told = crate::extensions::keep_messages_from_telegram(&rdv.home.dirs);
    open_to(0o700);
    assert!(told.is_err());
}
