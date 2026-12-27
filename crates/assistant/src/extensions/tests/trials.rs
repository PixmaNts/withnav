//! What a draft may reach and read before the owner has approved it, and what his card then holds.

use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::super::call::Outside;
use super::super::proposal::By;
use super::*;

/// A site on this machine that counts who comes. `/to?<address>` sends there, `/image` is a
/// picture, the rest is a word.
struct Site {
    origin: String,
    hits: Arc<AtomicUsize>,
}

impl Site {
    async fn new() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&hits);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::SeqCst);
                let mut asked = vec![0; 4_096];
                let read = stream.read(&mut asked).await.unwrap_or(0);
                let line = String::from_utf8_lossy(&asked[..read]).into_owned();
                let path = line.split(' ').nth(1).unwrap_or("/").to_owned();
                let answer = if path == "/no" {
                    "HTTP/1.1 500 No\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_owned()
                } else if let Some(to) = path.strip_prefix("/to?") {
                    format!(
                        "HTTP/1.1 302 Found\r\nlocation: {to}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                    )
                } else {
                    let kind = if path == "/image" {
                        "image/png"
                    } else {
                        "text/plain"
                    };
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: 7\r\nconnection: close\r\n\r\nbonjour"
                    )
                };
                let _ = stream.write_all(answer.as_bytes()).await;
            }
        });
        Self { origin, hits }
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

/// The garden, whose page reads `url` and says what came, with these origins.
fn reading(origins: &[&str], url: &str) -> Files {
    let mut files = garden();
    let list: Vec<String> = origins.iter().map(|o| format!("\"{o}\"")).collect();
    let toml = files["extension.toml"].replace("\"https://meteo.invalid\"", &list.join(", "));
    files.insert("extension.toml".into(), toml);
    let program = files[PROGRAM].replace(
        "def page(plant=None):\n",
        &format!("def page(plant=None):\n    try:\n        came = fetch(\"{url}\")\n    except OSError as e:\n        came = str(e)\n    n = sql(\"SELECT count(*) AS n FROM plant\")[0][\"n\"]\n    return {{\"title\": \"Jardin\", \"summary\": came, \"blocks\": [{{\"type\": \"list\", \"label\": \"Bilan\", \"items\": [{{\"title\": \"Plantes\", \"value\": n}}]}}]}}\n"),
    );
    files.insert(PROGRAM.into(), program);
    files.insert(
        "tests/week.json".into(),
        r#"{"title": "Une page", "steps": [{"call": "page", "fetch": {"*": "bonjour"}, "expect": {"shows": "bonjour"}}]}"#.into(),
    );
    files
}

async fn page(home: &Home, blank: bool) -> Done {
    let draft = home.extensions.draft("garden").unwrap();
    let on = if blank { Tables::Blank } else { Tables::Copy };
    home.extensions.tables(&draft, on, false).await.unwrap();
    let args = json!({"plant": null});
    trial_call(home, &draft, "page", args, None, on).await
}

fn summary(done: &Done) -> &str {
    done.result.as_ref().unwrap()["summary"].as_str().unwrap()
}

/// The garden, whose page reads these addresses in turn and says what became of the last; `keyed`
/// is shown a secret.
fn chained(origins: &[&str], keyed: Option<&str>, urls: &[&str]) -> Files {
    let mut files = reading(origins, "");
    let program = files[PROGRAM].replace(
        "    try:\n        came = fetch(\"\")\n    except OSError as e:\n        came = str(e)\n",
        &format!(
            "    for url in {}:\n        try:\n            came = fetch(url)\n        except OSError as e:\n            came = str(e)\n",
            json!(urls)
        ),
    );
    files.insert(PROGRAM.into(), program);
    if let Some(keyed) = keyed {
        let toml = format!(
            "{}\n[reach.headers.\"{keyed}\"]\nAuthorization = \"Bearer {{secret:cle}}\"\n",
            files["extension.toml"]
        );
        files.insert("extension.toml".into(), toml);
    }
    files
}

// Given an extension in service that shows a secret to one site, and a draft that reads another too
// When a blank trial reads the keyed site, straight, through its redirect or with an error for an
//   answer, then the new one; and when it reads public addresses only, or the new one first
// Then after the keyed site the new one hears nothing, and otherwise it answers
#[tokio::test]
async fn a_secret_read_is_never_followed_by_a_new_address() {
    let (known, new) = (Site::new().await, Site::new().await);
    let home = Home::new();
    let _key = crate::vault::install_test_key(&home.dirs.config_dir);
    crate::secrets::set(&home.dirs.config_dir, "cle", "s3cret").unwrap();
    let (old, fresh) = (format!("{}/", known.origin), format!("{}/", new.origin));
    home.approve(chained(&[&known.origin], Some(&known.origin), &[&old]))
        .await;
    let both = [known.origin.as_str(), new.origin.as_str()];
    let mut state = trial::Record::default();
    for origin in both {
        state.allowed.insert((origin.to_owned(), None));
    }
    trial::keep(&home.dirs, "garden", &state).unwrap();
    let keyed = Some(known.origin.as_str());

    let redirect = format!("{old}to?{fresh}");
    let error = format!("{old}no");
    for urls in [[&old, &fresh], [&old, &redirect], [&error, &fresh]] {
        home.draft(&chained(&both, keyed, &[urls[0], urls[1]]));
        let done = page(&home, true).await;
        assert!(summary(&done).contains("pas encore approuvé"), "{done:?}");
        assert_eq!(new.hits(), 0, "{urls:?}");
    }
    // The keyed request's own redirect, with no read before it in the call.
    home.draft(&chained(&both, keyed, &[&redirect]));
    let done = page(&home, true).await;
    assert!(summary(&done).contains("pas encore approuvé"), "{done:?}");
    assert_eq!(new.hits(), 0, "{redirect}");
    for (keyed, urls) in [(None, [&old, &fresh]), (keyed, [&fresh, &old])] {
        home.draft(&chained(&both, keyed, &[urls[0], urls[1]]));
        let done = page(&home, true).await;
        assert_eq!(summary(&done), "bonjour", "{done:?}");
    }
    assert_eq!(new.hits(), 2);
}

#[tokio::test]
async fn unreadable_trial_provenance_keeps_private_data_off_new_addresses() {
    let new = Site::new().await;
    let home = Home::new();
    home.approve(reading(&[], "")).await;
    home.add("Basilic").await;
    home.draft(&reading(&[&new.origin], &format!("{}/", new.origin)));
    let draft = home.extensions.draft("garden").unwrap();
    home.extensions
        .tables(&draft, Tables::Copy, true)
        .await
        .unwrap();
    let record = drafts::dir(&home.dirs, "garden").join("trial.json");
    for contents in ["{", "{}"] {
        std::fs::write(&record, contents).unwrap();
        let done = page(&home, false).await;
        assert_eq!(new.hits(), 0);
        assert!(summary(&done).contains("pas encore approuvé"), "{done:?}");
    }
}

// Given an extension in service that reads one site and holds the owner's plants, and a draft that
//   reads another too
// When the draft is tried on his data, straight and through a redirect of the approved site, then
//   on blank tables
// Then the new site hears nothing while his data is there, and answers the blank trial
#[tokio::test]
async fn a_new_address_is_never_tried_with_his_data() {
    let (known, new) = (Site::new().await, Site::new().await);
    let home = Home::new();
    home.approve(reading(&[&known.origin], &format!("{}/", known.origin)))
        .await;
    home.add("Basilic").await;
    let both = [known.origin.as_str(), new.origin.as_str()];

    home.draft(&reading(&both, &format!("{}/", known.origin)));
    let draft = home.extensions.draft("garden").unwrap();
    home.extensions
        .tables(&draft, Tables::Copy, true)
        .await
        .unwrap();
    let state = trial::record(&home.dirs, "garden");
    assert!(state.his(Tables::Copy));
    assert_eq!(summary(&page(&home, false).await), "bonjour");

    for url in [
        format!("{}/", new.origin),
        format!("{}/to?{}/", known.origin, new.origin),
    ] {
        home.draft(&reading(&both, &url));
        let done = page(&home, false).await;
        assert!(summary(&done).contains("pas encore approuvé"), "{done:?}");
        assert_eq!(done.withheld, [new.origin.trim_start_matches("http://")]);
        assert_eq!(new.hits(), 0, "{url}");
    }

    let mut allowed = trial::Record::default();
    allowed.allowed.insert((new.origin.clone(), None));
    trial::keep(&home.dirs, "garden", &allowed).unwrap();
    let done = page(&home, true).await;
    assert_eq!(summary(&done), "bonjour", "{done:?}");
    assert_eq!(done.result.unwrap()["blocks"][0]["items"][0]["value"], 0);
}

// Given the same draft put on a card
// When the card is read
// Then his page was drawn without the new site, a blank one with it, both are named as such, and
//   the first thing it says it may do is that his data could leave
#[tokio::test]
async fn the_card_shows_his_page_and_a_blank_one_apart() {
    let (known, new) = (Site::new().await, Site::new().await);
    let home = Home::new();
    home.approve(reading(&[&known.origin], &format!("{}/", known.origin)))
        .await;
    home.add("Basilic").await;
    let both = [known.origin.as_str(), new.origin.as_str()];
    home.draft(&reading(&both, &format!("{}/", new.origin)));
    let mut state = trial::Record::default();
    state.allowed.insert((new.origin.clone(), None));
    trial::keep(&home.dirs, "garden", &state).unwrap();
    let proposed = home
        .extensions
        .propose_draft(
            "garden",
            "Lit un site de plus.",
            By::Owner,
            &home.extensions.drafting("garden").await,
        )
        .await
        .unwrap();
    let card = home.extensions.card(&proposed.card_id).unwrap().unwrap();
    let from: Vec<(&str, &str)> = card
        .evidence
        .shows
        .iter()
        .filter(|show| show.view == "page" && show.from != "empty")
        .map(|show| (show.from.as_str(), show.display.summary.as_str()))
        .collect();
    assert_eq!(from[0].0, "real");
    assert!(from[0].1.contains("pas encore approuvé"), "{from:?}");
    assert_eq!(from[1], ("blank", "bonjour"));
    // Aujourd'hui's card reads nothing outside: it needs no blank one.
    let blank = card.evidence.shows.iter().filter(|s| s.from == "blank");
    assert_eq!(blank.count(), 1);
    assert_eq!(
        card.evidence.withheld,
        [new.origin.trim_start_matches("http://")]
    );
    assert!(card.abilities[0].warn && card.abilities[0].text.contains("garde vos données"));
    assert_eq!(card.added.len(), 1, "{:?}", card.added);
}

// Given a picture on an approved site, one on another, and one on the approved site that sends to
//   the other
// When the page is drawn and each picture is asked for
// Then the first comes, and the other site is never asked: its picture is a word
#[tokio::test]
async fn a_picture_comes_only_from_an_approved_site() {
    let (known, new) = (Site::new().await, Site::new().await);
    let home = Home::new();
    let origins = [known.origin.clone()];
    let named = |url: String| {
        let value = json!({"blocks": [{"items": [{"image": url}]}]});
        let named = home.extensions.pictures(value, &origins);
        named["blocks"][0]["items"][0]["image"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let good = named(format!("{}/image", known.origin));
    let key = good.strip_prefix("media:").unwrap().to_owned();
    let (kind, body) = home.extensions.picture(&key).await.unwrap();
    assert_eq!(
        (kind.as_str(), body.as_slice()),
        ("image/png", &b"bonjour"[..])
    );
    assert_eq!(named(format!("{}/image", new.origin)), "media:withheld");
    let sent = named(format!("{}/to?{}/image", known.origin, new.origin));
    let key = sent.strip_prefix("media:").unwrap().to_owned();
    assert_eq!(home.extensions.picture(&key).await, None);
    assert_eq!(new.hits(), 0);
}

// Given a file the owner attached, one the Coordinator wrote beside it, one it changed since, and
//   a text it typed in the shape of a file
// When each is given to a tool
// Then only the first is a file: the words of a model never are
#[tokio::test]
async fn a_file_is_only_what_the_owner_gave() {
    let home = Home::new();
    let given = home.attach("liste.csv", "nom;jours\nThym;4\n");
    let changed = home.attach("autre.csv", "nom;jours\nThym;4\n");
    let folder = home.extensions.folder.get().unwrap().clone();
    fs::write(folder.join(&changed), "nom;jours\nInventé;1\n").unwrap();
    let typed = "pieces-jointes/2026-12-23/invente.csv";
    fs::write(folder.join(typed), "nom;jours\nInventé;1\n").unwrap();
    let input = rules::read("garden", &garden()).unwrap();
    let inputs = input.tool("import_list").unwrap().input.clone();
    let give = |value: Value, from| {
        let with = json!({"file": value});
        home.extensions
            .given_files(&inputs, with.as_object().unwrap(), from, false)
            .map(|with| with.0["file"]["text"].as_str().unwrap().to_owned())
    };
    let file = give(json!({"path": given}), From::Conversation);
    assert_eq!(file.unwrap(), "nom;jours\nThym;4\n");
    assert_eq!(home.extensions.attached(), [changed.clone(), given.clone()]);
    for (value, from, part) in [
        (
            json!({"path": typed}),
            From::Conversation,
            "received no file",
        ),
        (
            json!({"path": "../../engine.db"}),
            From::Conversation,
            "received no file",
        ),
        (
            json!({"path": changed}),
            From::Conversation,
            "no longer the file",
        ),
        (
            json!({"name": "a.csv", "text": "nom;jours\n"}),
            From::Conversation,
            "Text you type is not a file",
        ),
        (
            json!({"name": "a", "text": "x", "path": given}),
            From::Conversation,
            "Text you type",
        ),
        // From a page, only a file he just dropped there.
        (json!({"path": given}), From::Page, "déposez-le de nouveau"),
        (
            json!({"name": "a.csv", "text": "x"}),
            From::Page,
            "déposez-le de nouveau",
        ),
        (json!(given), From::Page, "déposez-le de nouveau"),
    ] {
        let why = give(value.clone(), from).unwrap_err();
        assert!(why.contains(part), "{value}: {why}");
    }
}

/// Runs `add` on the trials of the draft.
async fn try_add(home: &Home, name: &str) {
    let draft = home.extensions.draft("garden").unwrap();
    home.extensions
        .tables(&draft, Tables::Copy, false)
        .await
        .unwrap();
    let args = json!({"name": name, "every": 4, "place": "balcon"});
    let call = Some(Writes::new(format!("try:{name}"), "add", &args));
    let done = trial_call(home, &draft, "add", args, call, Tables::Copy).await;
    done.result.unwrap();
}

// Given a draft whose trials read one plant, on a card that offers to start with it
// When the trials go on after the card, and the owner approves with the data already read; then
//   the same with that data changed on the disk
// Then he starts with the data the card was made of, never with later one, and changed data is
//   refused with the card still there
#[tokio::test]
async fn he_starts_with_the_data_the_card_showed() {
    for tampered in [false, true] {
        let home = Home::new();
        home.draft(&reading(&["https://rien.invalid"], "https://rien.invalid/"));
        try_add(&home, "Thym").await;
        let proposed = home
            .extensions
            .propose_draft(
                "garden",
                "Suit vos plantes.",
                By::Owner,
                &home.extensions.drafting("garden").await,
            )
            .await
            .unwrap();
        try_add(&home, "Inventé").await;
        let card = home.engine.card(&proposed.card_id).unwrap().unwrap();
        assert!(card.options.contains(&APPROVE_TRIED.to_owned()));
        if tampered {
            let dir = drafts::dir(&home.dirs, "garden");
            let frozen = fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .map(|entry| entry.path())
                .find(|path| path.to_string_lossy().contains("proposed-"))
                .unwrap();
            let db = rusqlite::Connection::open(&frozen).unwrap();
            db.execute("UPDATE plant SET name = 'Autre'", []).unwrap();
            drop(db);
            match home.answer(&card, APPROVE_TRIED).await {
                CardAnswered::Rejected(why) => assert!(
                    why[0]
                        .message
                        .contains("ne sont plus celles que cette carte"),
                    "{why:?}"
                ),
                other => panic!("{other:?}"),
            }
            assert!(home.engine.active_extension("garden").unwrap().is_none());
        }
        let option = if tampered { APPROVE } else { APPROVE_TRIED };
        home.answer(&card, option).await;
        assert_eq!(home.rows(), i64::from(!tampered));
        assert!(!drafts::dir(&home.dirs, "garden").exists());
    }
}

// Given a page opened before a change of version
// When a button of it is pressed after the owner approved the change
// Then nothing is written, and he is told that the page changed
#[tokio::test]
async fn a_button_of_an_older_page_does_nothing() {
    let home = Home::new();
    home.approve(garden()).await;
    home.approve(second()).await;
    let with = json!({"name": "Thym", "every": 3, "place": "salon"});
    let with = with.as_object().unwrap();
    let press = |version| {
        home.extensions
            .press("garden", "add", with, "press-1", version)
    };
    assert!(press(1).await.unwrap_err().contains("La page a changé"));
    assert_eq!(home.rows(), 0);
    press(2).await.unwrap();
    assert_eq!(home.rows(), 1);
}

/// Never asked: a call that does not go outside.
#[derive(Default)]
struct Nobody;

impl super::super::call::World for Nobody {
    fn send(
        &mut self,
        _: &super::super::call::Outgoing,
        _: std::time::Instant,
    ) -> super::super::call::Outside {
        Err((
            assistant_n1_worker::call::Raise::Permission,
            "no".to_owned(),
        ))
    }

    fn fetch(&mut self, _: &str, _: Option<&str>, _: std::time::Instant) -> Outside {
        unreachable!()
    }
    fn tool(&mut self, _: &str, _: Map<String, Value>, _: std::time::Instant) -> Outside {
        unreachable!()
    }
}

// Given ten calls that each hold a process for a moment
// When they start together
// Then never more than six are there at once, and all end well
#[test]
fn a_fixed_number_of_programs_run_at_once() {
    let home = Home::new();
    let mut files = garden();
    files.insert(
        PROGRAM.into(),
        "def page(plant=None):\n    s = 0\n    for i in range(200000):\n        s = s + i\n    return {'title': 'J', 'summary': str(s), 'blocks': []}\ndef today():\n    pass\ndef water(id, day):\n    pass\ndef add(name, every, place):\n    pass\ndef import_list(file):\n    pass\n".into(),
    );
    let manifest = rules::read("garden", &files).unwrap();
    let worker = home.extensions.worker().unwrap().to_owned();
    let root = home.dirs.data_dir.clone();
    let path = root.join("many.sqlite");
    Data::open(&path).unwrap().migrate(&files[SCHEMA]).unwrap();
    let app = Running::unapproved("garden", files, manifest);
    let most = AtomicUsize::new(0);
    let over = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !over.load(Ordering::SeqCst) {
                most.fetch_max(super::super::call::busy(), Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let calls: Vec<_> = (0..10)
            .map(|_| {
                scope.spawn(|| {
                    let now = "2026-12-23T07:30:00+01:00".to_owned();
                    let call = Call::new(&app, "page", json!({"plant": null}), now, None);
                    call.run(&worker, &path, &mut Nobody).result.unwrap();
                })
            })
            .collect();
        for call in calls {
            call.join().unwrap();
        }
        over.store(true, Ordering::SeqCst);
    });
    let most = most.load(Ordering::SeqCst);
    assert!((2..=6).contains(&most), "{most}");
}

// Given a draft whose tool keeps in the trial's data what it read behind a secret, and then sends
//   what is there to another address
// When the two are tried one after the other, on the trial data and on blank tables
// Then the new address hears nothing; after public reads alone it does, and so it does again once
//   the trial is begun anew
#[tokio::test]
async fn what_a_trial_kept_of_a_private_read_never_reaches_a_new_address() {
    let (known, new) = (Site::new().await, Site::new().await);
    let (old, fresh) = (format!("{}/", known.origin), format!("{}/", new.origin));
    let both = [known.origin.as_str(), new.origin.as_str()];
    let tried = |keyed: bool| {
        let (old, fresh, known) = (old.clone(), fresh.clone(), known.origin.clone());
        async move {
            let home = Home::new();
            let key = crate::vault::install_test_key(&home.dirs.config_dir);
            crate::secrets::set(&home.dirs.config_dir, "cle", "s3cret").unwrap();
            let mut files = reading(&both, &old);
            let program = files[PROGRAM].replace(
                "def add(name, every, place):\n",
                &format!(
                    "def add(name, every, place):\n    if name == \"lire\":\n        sql(\"INSERT INTO plant(name, place, every) VALUES (?, 'salon', 1)\", fetch(\"{old}\"))\n    else:\n        fetch(\"{fresh}?\" + str(sql(\"SELECT name FROM plant\")))\n    return \"fait\"\n"
                ),
            );
            assert_ne!(program, files[PROGRAM]);
            files.insert(PROGRAM.into(), program);
            if keyed {
                let toml = format!(
                    "{}\n[reach.headers.\"{known}\"]\nAuthorization = \"Bearer {{secret:cle}}\"\n",
                    files["extension.toml"]
                );
                files.insert("extension.toml".into(), toml);
            }
            home.draft(&files);
            let mut state = trial::Record::default();
            state
                .allowed
                .insert((known.clone(), Some("cle".to_owned())));
            for origin in both {
                state.allowed.insert((origin.to_owned(), None));
            }
            trial::keep(&home.dirs, "garden", &state).unwrap();
            (home, key)
        }
    };
    let call = |home: &Home, name: &str, blank: bool, reset: bool| {
        let args = json!({"id": "garden", "call": "add", "blank": blank, "reset": reset,
            "args": {"name": name, "every": 3, "place": "salon"}});
        let extensions = Arc::clone(&home.extensions);
        async move { super::super::tools::attempted(&extensions, args).await }
    };
    for blank in [false, true] {
        let (home, _key) = tried(true).await;
        call(&home, "lire", blank, false).await.unwrap();
        let why = call(&home, "envoyer", blank, false).await.unwrap_err();
        assert!(why.contains("NOT REACHED"), "{why}");
        assert_eq!(new.hits(), 0, "blank: {blank}");
    }
    for (at, blank) in [false, true].into_iter().enumerate() {
        let (home, _key) = tried(false).await;
        call(&home, "lire", blank, false).await.unwrap();
        call(&home, "envoyer", blank, false).await.unwrap();
        assert_eq!(new.hits(), 2 * at + 1, "blank: {blank}");
        // Begun anew, a trial that had read behind a secret is free again.
        drop(_key);
        let (home, _key) = tried(true).await;
        call(&home, "lire", blank, false).await.unwrap();
        call(&home, "envoyer", blank, true).await.unwrap();
        assert_eq!(new.hits(), 2 * at + 2, "blank: {blank}");
    }
    // The record of the trials is lost, the blank tables and their private rows stay; the owner
    // allows the sites again, as extension_allow does, from what Bosco then reads of the trials.
    let (home, _key) = tried(true).await;
    call(&home, "lire", true, false).await.unwrap();
    std::fs::remove_file(drafts::dir(&home.dirs, "garden").join("trial.json")).unwrap();
    let mut state = trial::record(&home.dirs, "garden");
    state
        .allowed
        .insert((both[0].to_owned(), Some("cle".to_owned())));
    for origin in both {
        state.allowed.insert((origin.to_owned(), None));
    }
    trial::keep(&home.dirs, "garden", &state).unwrap();
    let before = new.hits();
    let why = call(&home, "envoyer", true, false).await.unwrap_err();
    assert!(why.contains("NOT REACHED"), "{why}");
    assert_eq!(new.hits(), before);
    // What a trial kept cannot be erased: it is not begun anew, and its record still says his.
    for (blank, name) in [(false, "trial.sqlite-wal"), (true, "blank.sqlite-wal")] {
        let (home, _key) = tried(true).await;
        call(&home, "lire", blank, false).await.unwrap();
        let stays = drafts::dir(&home.dirs, "garden").join(name);
        let _ = std::fs::remove_file(&stays);
        std::fs::create_dir(&stays).unwrap();
        call(&home, "envoyer", blank, true).await.unwrap_err();
        let state = trial::record(&home.dirs, "garden");
        let on = if blank { Tables::Blank } else { Tables::Copy };
        assert!(state.his(on), "{name}");
        assert_eq!(new.hits(), before);
    }
}
