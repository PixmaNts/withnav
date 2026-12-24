//! Photos, albums and the other things the owner sends on Telegram.

use base64::Engine as _;
use withnav_harness::session::attachments::{MAX_IMAGE_BYTES, fixtures};

use super::*;

/// A host whose model sees images, its private chat and forum open, and a channel past its
/// first start.
async fn opened(sees: bool) -> (FakeBot, Host) {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    let path = host.dirs.models_path();
    let mut models: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for model in models["models"].as_object_mut().unwrap().values_mut() {
        model["images"] = json!(sees);
    }
    std::fs::write(&path, models.to_string()).unwrap();
    host.telegram_file(&forum_file());
    host.channel(&bot).poll_once().await.unwrap();
    (bot, host)
}

/// Update `id` of the owner's private chat carrying `content`'s fields.
fn media(id: i64, content: Value) -> Value {
    let mut update = owners(id, "");
    let message = update["message"].as_object_mut().unwrap();
    message.remove("text");
    message.extend(content.as_object().unwrap().clone());
    update
}

fn photo(file_id: &str) -> Value {
    json!({"photo": [{"file_id": file_id, "width": 90, "height": 90, "file_size": 100}]})
}

fn document(file_id: &str, name: &str, size: usize) -> Value {
    json!({"document": {"file_id": file_id, "file_name": name, "file_size": size,
                        "mime_type": "application/octet-stream"}})
}

fn captioned(mut content: Value, caption: &str) -> Value {
    content["caption"] = json!(caption);
    content
}

fn in_album(mut content: Value, group: &str) -> Value {
    content["media_group_id"] = json!(group);
    content
}

fn png() -> Vec<u8> {
    fixtures::png(3, 2)
}

impl FakeBot {
    /// The `file_id` of every `getFile`, in order.
    async fn fetched(&self) -> Vec<String> {
        self.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path().ends_with("/getFile"))
            .map(|r| {
                let body: Value = serde_json::from_slice(&r.body).unwrap();
                body["file_id"].as_str().unwrap().to_owned()
            })
            .collect()
    }

    fn file(&self, file_id: &str, bytes: Vec<u8>) {
        self.files.lock().unwrap().insert(file_id.to_owned(), bytes);
    }

    async fn texts(&self) -> Vec<String> {
        self.deliveries().await.into_iter().map(|d| d.2).collect()
    }
}

/// The content of the last user message of the last model request.
async fn said_to_model(host: &Host) -> String {
    let requests = support::model_requests(&host.provider).await;
    let Some(last) = requests.last() else {
        return String::new();
    };
    last["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "user")
        .map_or_else(String::new, |m| m["content"].to_string())
}

fn data_url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn images_in(content: &str) -> usize {
    content.matches("data:image/").count()
}

async fn turns(host: &Host) -> usize {
    support::model_requests(&host.provider).await.len()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_photo_reaches_the_persona_in_its_largest_size_that_fits() {
    let (bot, host) = opened(true).await;
    bot.file("fit", png());
    let sizes = json!({"photo": [
        {"file_id": "small", "width": 90, "height": 60, "file_size": 100},
        {"file_id": "fit", "width": 800, "height": 600, "file_size": 1000},
        {"file_id": "huge", "width": 2560, "height": 1920, "file_size": MAX_IMAGE_BYTES + 1},
    ]});
    bot.queue(vec![media(1, captioned(sizes, "Que vois-tu ?"))]);
    host.channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.fetched().await, ["fit"]);
    let said = said_to_model(&host).await;
    assert!(said.contains("Que vois-tu ?"), "{said}");
    assert!(said.contains(&data_url(&png())), "{said}");
    assert_eq!(bot.texts().await, ["done"]);
    assert!(host.thread().is_some());
    host.personas.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_photo_without_caption_reaches_the_topics_persona() {
    let (bot, host) = opened(true).await;
    bot.file("p", png());
    let mut update = forum_update(1, OWNER_ID, Some(3), "");
    let message = update["message"].as_object_mut().unwrap();
    message.remove("text");
    message.extend(photo("p").as_object().unwrap().clone());
    bot.queue(vec![update]);
    host.channel(&bot).poll_once().await.unwrap();
    assert_eq!(images_in(&said_to_model(&host).await), 1);
    assert_eq!(host.threads()["forum:topic:3"].0, "budget");
    host.personas.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_caption_that_looks_like_a_command_is_only_a_caption() {
    let (bot, host) = opened(true).await;
    bot.file("p", png());
    bot.queue(vec![owners(1, "Bonjour")]);
    host.channel(&bot).poll_once().await.unwrap();
    let thread = host.thread();
    bot.queue(vec![media(2, captioned(photo("p"), "/new"))]);
    host.channel(&bot).poll_once().await.unwrap();
    assert_eq!(host.thread(), thread);
    let said = said_to_model(&host).await;
    assert!(said.contains("/new"), "{said}");
    assert_eq!(images_in(&said), 1);
    host.personas.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_document_is_taken_by_its_bytes_and_anything_else_is_named() {
    let (bot, host) = opened(true).await;
    bot.file("img", png());
    bot.file("fake", b"%PDF-1.7 not an image".to_vec());
    bot.queue(vec![media(1, document("img", "scan.bin", 100))]);
    host.channel(&bot).poll_once().await.unwrap();
    assert_eq!(images_in(&said_to_model(&host).await), 1);
    let before = turns(&host).await;
    bot.queue(vec![media(2, document("fake", "facture.png", 100))]);
    host.channel(&bot).poll_once().await.unwrap();
    bot.queue(vec![media(
        3,
        document("big", "plan.png", MAX_IMAGE_BYTES + 1),
    )]);
    host.channel(&bot).poll_once().await.unwrap();
    assert_eq!(turns(&host).await, before);
    assert_eq!(bot.fetched().await, ["img", "fake"]);
    assert_eq!(
        bot.texts().await[1..],
        [
            "Bosco ne lit pas encore le fichier « facture.png » ici. La page de Bosco prend des \
             fichiers : joignez-le là.",
            "Le fichier « plan.png » est trop lourd pour une image (3,75 Mo au plus). Réduisez-le, \
             envoyez-le comme photo, ou joignez-le sur la page de Bosco.",
        ]
    );
    host.personas.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_bosco_does_not_read_is_said_in_one_line_and_never_fetched() {
    let (bot, host) = opened(true).await;
    let mut forwarded = photo("f");
    forwarded["forward_date"] = json!(1);
    let file = json!({"file_id": "x"});
    bot.queue(vec![
        media(1, json!({"voice": file})),
        media(2, json!({"video": file})),
        media(3, json!({"sticker": file})),
        media(4, json!({"location": {"latitude": 1.0, "longitude": 2.0}})),
        media(5, json!({"animation": file, "document": file})),
        media(6, forwarded),
        media(7, json!({"new_chat_title": "x"})),
        media(8, json!({"story": {"id": 1}})),
    ]);
    host.channel(&bot).poll_once().await.unwrap();
    let mut texts = bot.texts().await;
    texts.sort();
    let line = |what: &str| {
        format!("Bosco ne lit pas encore {what} ici. La page de Bosco prend des fichiers.")
    };
    let mut expected: Vec<String> = [
        "les messages vocaux",
        "les vidéos",
        "les autocollants",
        "les positions",
        "les animations",
        "les stories",
        "ce qui est transféré",
    ]
    .map(line)
    .into();
    expected.sort();
    assert_eq!(texts, expected);
    assert!(bot.fetched().await.is_empty());
    assert_eq!(turns(&host).await, 0);
    host.personas.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_is_said_or_fetched_for_anyone_else() {
    let (bot, host) = opened(true).await;
    let mut stranger = media(1, photo("p"));
    stranger["message"]["from"]["id"] = json!(9);
    let mut voice = media(2, json!({"voice": {"file_id": "v"}}));
    voice["message"]["chat"]["id"] = json!(9);
    let mut undeclared = forum_update(3, OWNER_ID, Some(99), "");
    undeclared["message"]["photo"] = photo("p")["photo"].clone();
    bot.queue(vec![stranger, voice, undeclared]);
    host.channel(&bot).poll_once().await.unwrap();
    assert!(bot.fetched().await.is_empty());
    assert!(bot.texts().await.is_empty());
    host.personas.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_album_split_over_two_polls_is_one_message() {
    let (bot, host) = opened(true).await;
    bot.file("a", png());
    bot.file("b", fixtures::jpeg(4, 4));
    let first = media(1, in_album(captioned(photo("a"), "Les deux"), "g"));
    let mut stranger = owners(2, "Intrus");
    stranger["message"]["from"]["id"] = json!(9);
    let second = media(3, in_album(photo("b"), "g"));
    let channel = host.channel(&bot);
    let mut jobs = tokio::task::JoinSet::new();
    bot.queue(vec![first.clone()]);
    channel.poll_detached(&mut jobs).await.unwrap();
    bot.queue(vec![first, stranger, second]);
    channel.poll_detached(&mut jobs).await.unwrap();
    while jobs.join_next().await.is_some() {}
    channel.poll_once().await.unwrap();
    assert_eq!(turns(&host).await, 1);
    let said = said_to_model(&host).await;
    assert!(said.contains("Les deux"), "{said}");
    assert_eq!(images_in(&said), 2, "{said}");
    assert_eq!(bot.texts().await, ["done"]);
    assert_eq!(bot.fetched().await, ["a", "b"]);
    host.personas.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_album_takes_eight_images_and_names_the_rest() {
    let (bot, host) = opened(true).await;
    let mut updates = Vec::new();
    for i in 1..=10 {
        bot.file(&format!("p{i}"), png());
        updates.push(media(i, in_album(photo(&format!("p{i}")), "g")));
    }
    bot.queue(updates);
    host.channel(&bot).poll_once().await.unwrap();
    assert_eq!(turns(&host).await, 1);
    assert_eq!(images_in(&said_to_model(&host).await), 8);
    assert_eq!(
        bot.texts().await,
        [
            "Non lu : l’image 9 (8 images au plus), l’image 10 (8 images au plus). La page de \
             Bosco prend des fichiers.",
            "done"
        ]
    );
    host.personas.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_model_that_does_not_see_images_is_named_and_nothing_is_stored() {
    let (bot, host) = opened(false).await;
    bot.file("p", png());
    bot.queue(vec![media(1, photo("p"))]);
    host.channel(&bot).poll_once().await.unwrap();
    assert_eq!(
        bot.texts().await,
        [
            "Le modèle « mock/mock-model » ne lit pas les images : rien n’est enregistré. S’il les \
             lit, cochez « Images » pour lui dans Administration › Modèles, sinon choisissez un \
             modèle qui les lit."
        ]
    );
    assert_eq!(turns(&host).await, 0);
    assert!(host.thread().is_none());
    assert!(
        host.conversations("coordinator")
            .await
            .contains("\"sessions\":[]")
    );
    host.personas.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_conversation_asks_for_a_new_one() {
    let (bot, host) = opened(true).await;
    bot.file("p", png());
    bot.queue(vec![owners(1, "Bonjour")]);
    host.channel(&bot).poll_once().await.unwrap();
    let thread = host.thread().unwrap();
    let service = host
        .personas
        .service(assistant::personas::Persona::Coordinator)
        .unwrap();
    let store = service.attachments().unwrap();
    for _ in 0..64 {
        store.insert(&thread, None, &png()).unwrap();
    }
    bot.queue(vec![media(2, photo("p"))]);
    host.channel(&bot).poll_once().await.unwrap();
    assert_eq!(turns(&host).await, 1);
    assert_eq!(
        bot.texts().await[1],
        "Cette conversation a atteint sa limite de 64 images. Écrivez /new, puis renvoyez \
         l’image."
    );
    host.personas.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_too_large_gone_endless_or_moved_is_said_without_the_token() {
    let (bot, host) = opened(true).await;
    let elsewhere = MockServer::start().await;
    bot.file("big", vec![0; MAX_IMAGE_BYTES + 1]);
    bot.file("slow", png());
    bot.file("moved", png());
    bot.file("broken", png()[..20].to_vec());
    bot.stalls("slow");
    bot.redirects("moved", &elsewhere.uri());
    let mut id = 0;
    for file in ["big", "gone", "slow", "moved", "broken"] {
        id += 1;
        bot.queue(vec![media(id, photo(file))]);
        host.channel(&bot)
            .with_download_timeout(Duration::from_secs(1))
            .poll_once()
            .await
            .unwrap();
    }
    let gone = "Je n’ai pas pu recevoir l’image de Telegram. Renvoyez-la.";
    assert_eq!(
        bot.texts().await,
        [
            "L’image est trop lourde (3,75 Mo au plus). Réduisez-la, ou joignez-la sur la page de \
             Bosco.",
            gone,
            gone,
            gone,
            "Je n’ai pas pu lire l’image : elle est abîmée ou trop grande en pixels. Renvoyez-la.",
        ]
    );
    assert!(elsewhere.received_requests().await.unwrap().is_empty());
    assert_eq!(turns(&host).await, 0);
    let state = host.state().to_string();
    for text in bot.texts().await.iter().chain([&state]) {
        assert!(!text.contains(BOT_TOKEN), "{text}");
    }
    host.personas.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_throttled_get_file_is_tried_again() {
    let (bot, host) = opened(true).await;
    bot.file("p", png());
    bot.throttle(&[1]);
    bot.queue(vec![media(1, photo("p"))]);
    host.channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.fetched().await, ["p", "p"]);
    assert_eq!(images_in(&said_to_model(&host).await), 1);
    host.personas.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_album_while_a_card_waits_is_refused_once_and_not_fetched() {
    let (bot, host) = opened(true).await;
    bot.queue(vec![owners(1, "call tasks_read {}")]);
    host.channel(&bot).poll_once().await.unwrap();
    bot.queue(vec![
        media(2, in_album(photo("a"), "g")),
        media(3, in_album(photo("b"), "g")),
    ]);
    host.channel(&bot).poll_once().await.unwrap();
    assert_eq!(
        bot.texts().await[1..],
        [
            "Pas reçu : la conversation attend votre réponse à une carte. Répondez sur la page de \
             Bosco, puis renvoyez."
        ]
    );
    assert!(bot.fetched().await.is_empty());
    host.personas.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_during_a_download_loses_that_message_and_says_so_once() {
    let (bot, host) = opened(true).await;
    bot.file("p", png());
    bot.stalls("p");
    bot.queue(vec![media(1, photo("p"))]);
    let mut jobs = tokio::task::JoinSet::new();
    host.channel(&bot).poll_detached(&mut jobs).await.unwrap();
    while bot.fetched().await.is_empty() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    jobs.shutdown().await;
    let channel = host.channel(&bot);
    channel.poll_once().await.unwrap();
    channel.poll_once().await.unwrap();
    assert_eq!(
        bot.texts().await,
        ["Bosco a redémarré pendant qu’il recevait votre envoi : il est perdu. Renvoyez-le."]
    );
    assert_eq!(bot.fetched().await, ["p"]);
    assert_eq!(turns(&host).await, 0);
    host.personas.close().await;
}
