//! What a draft may reach and read before the owner has approved it, and what his proposal then holds.

use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::super::call::Outside;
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

async fn page(home: &Home) -> Done {
    let draft = home.extensions.draft("garden").unwrap();
    home.extensions.trial_data(&draft, false).await.unwrap();
    let args = json!({"plant": null});
    trial_call(home, &draft, "page", args, None).await
}

/// The owner's yes to the trials reaching `origin`, showing it `secret` if one is named.
async fn allow(home: &Home, origin: &str, secret: Option<&str>) {
    let ask = trial::Ask::Origin { origin, secret };
    let why = home
        .extensions
        .agree("garden", ask, None)
        .await
        .unwrap_err();
    let (_, question) = why.split_once("question = \"").unwrap();
    let question = question.strip_suffix('"').unwrap();
    home.extensions
        .agree("garden", ask, Some(question))
        .await
        .unwrap();
}

fn summary(done: &Done) -> &str {
    done.result.as_ref().unwrap()["summary"].as_str().unwrap()
}

// Given an extension in service that reads one site and holds the owner's plants, and a draft that
//   reads another too
// When the draft is tried, straight and through a redirect of the approved site, then once the
//   owner has accepted the new one
// Then the new site hears nothing before his yes, and answers on his data after it
#[tokio::test]
async fn a_new_address_is_heard_only_once_he_accepted_it() {
    let (known, new) = (Site::new().await, Site::new().await);
    let home = Home::new();
    home.approve(reading(&[&known.origin], &format!("{}/", known.origin)))
        .await;
    home.add("Basilic").await;
    let both = [known.origin.as_str(), new.origin.as_str()];

    home.draft(&reading(&both, &format!("{}/", known.origin)));
    assert_eq!(summary(&page(&home).await), "bonjour");

    for url in [
        format!("{}/", new.origin),
        format!("{}/to?{}/", known.origin, new.origin),
    ] {
        home.draft(&reading(&both, &url));
        let done = page(&home).await;
        assert!(summary(&done).contains("pas encore approuvé"), "{done:?}");
        assert_eq!(done.withheld, [new.origin.trim_start_matches("http://")]);
        assert_eq!(new.hits(), 0, "{url}");
    }

    allow(&home, &new.origin, None).await;
    let done = page(&home).await;
    assert_eq!(summary(&done), "bonjour", "{done:?}");
    assert_eq!(done.result.unwrap()["blocks"][0]["items"][0]["value"], 1);
    assert_eq!(new.hits(), 1);
}

// Given a draft that shows a secret to a site the owner accepted without it
// When it is tried, then once he accepted the site with the secret
// Then the site hears nothing before the second yes: he agrees to an address as it is shown
#[tokio::test]
async fn an_address_is_accepted_with_the_secret_it_is_shown() {
    let site = Site::new().await;
    let home = Home::new();
    let _key = crate::vault::install_test_key(&home.dirs.config_dir);
    crate::secrets::set(&home.dirs.config_dir, "cle", "s3cret").unwrap();
    let mut files = reading(&[&site.origin], &format!("{}/", site.origin));
    let toml = format!(
        "{}\n[reach.headers.\"{}\"]\nAuthorization = \"Bearer {{secret:cle}}\"\n",
        files["extension.toml"], site.origin
    );
    files.insert("extension.toml".into(), toml);
    home.draft(&files);
    allow(&home, &site.origin, None).await;
    let done = page(&home).await;
    assert!(summary(&done).contains("pas encore approuvé"), "{done:?}");
    assert!(
        summary(&done).contains("avec le secret « cle »"),
        "{done:?}"
    );
    assert_eq!(site.hits(), 0);
    allow(&home, &site.origin, Some("cle")).await;
    assert_eq!(summary(&page(&home).await), "bonjour");
}

// Given a draft that reads a new site, put on a proposal without the owner's yes, then with it
// When each proposal is read
// Then the first shows his page without the site and says so, the second the real page, and both
//   say first that his data could leave
#[tokio::test]
async fn the_proposal_shows_one_page_and_says_what_it_did_not_reach() {
    let (known, new) = (Site::new().await, Site::new().await);
    let home = Home::new();
    home.approve(reading(&[&known.origin], &format!("{}/", known.origin)))
        .await;
    home.add("Basilic").await;
    let both = [known.origin.as_str(), new.origin.as_str()];
    home.draft(&reading(&both, &format!("{}/", new.origin)));
    let proposed = async || {
        let held = home.extensions.drafting("garden").await;
        let proposed = home
            .extensions
            .propose_draft("garden", "Lit un site de plus.", None, &held)
            .await
            .unwrap();
        home.proposal(&proposed.proposal).await.app
    };
    let pages = |proposal: &assistant_api::extension::ShownExtension| {
        proposal
            .evidence
            .shows
            .iter()
            .filter(|show| show.view == "page" && show.from == "real")
            .map(|show| show.display.summary.clone())
            .collect::<Vec<_>>()
    };
    let proposal = proposed().await;
    let [page] = &pages(&proposal)[..] else {
        panic!("{:?}", proposal.evidence.shows);
    };
    assert!(page.contains("pas encore approuvé"), "{page}");
    assert_eq!(
        proposal.evidence.withheld,
        [new.origin.trim_start_matches("http://")]
    );
    assert!(proposal.abilities[0].warn && proposal.abilities[0].text.contains("garde vos données"));
    assert_eq!(proposal.added.len(), 1, "{:?}", proposal.added);
    assert_eq!(new.hits(), 0);

    allow(&home, &new.origin, None).await;
    let proposal = proposed().await;
    assert_eq!(pages(&proposal), ["bonjour"]);
    assert!(proposal.evidence.withheld.is_empty());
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
    let file = give(json!({"path": given}), Giver::Conversation);
    assert_eq!(file.unwrap(), "nom;jours\nThym;4\n");
    assert_eq!(home.extensions.attached(), [changed.clone(), given.clone()]);
    for (value, from, part) in [
        (
            json!({"path": typed}),
            Giver::Conversation,
            "received no file",
        ),
        (
            json!({"path": "../../engine.db"}),
            Giver::Conversation,
            "received no file",
        ),
        (
            json!({"path": changed}),
            Giver::Conversation,
            "no longer the file",
        ),
        (
            json!({"name": "a.csv", "text": "nom;jours\n"}),
            Giver::Conversation,
            "Text you type is not a file",
        ),
        (
            json!({"name": "a", "text": "x", "path": given}),
            Giver::Conversation,
            "Text you type",
        ),
        // From a page, only a file he just dropped there.
        (json!({"path": given}), Giver::Page, "déposez-le de nouveau"),
        (
            json!({"name": "a.csv", "text": "x"}),
            Giver::Page,
            "déposez-le de nouveau",
        ),
        (json!(given), Giver::Page, "déposez-le de nouveau"),
    ] {
        let why = give(value.clone(), from).unwrap_err();
        assert!(why.contains(part), "{value}: {why}");
    }
}

/// Runs `add` on the trials of the draft.
async fn try_add(home: &Home, name: &str) {
    let draft = home.extensions.draft("garden").unwrap();
    home.extensions.trial_data(&draft, false).await.unwrap();
    let args = json!({"name": name, "every": 4, "place": "balcon"});
    let call = Some(Writes::new(format!("try:{name}"), "add", &args));
    let done = trial_call(home, &draft, "add", args, call).await;
    done.result.unwrap();
}

// Given a draft whose trials read one plant, on a proposal that offers to start with it
// When the trials go on after the proposal, and the owner approves with the data already read
// Then he starts with the data the proposal was made of, never with later one
#[tokio::test]
async fn he_starts_with_the_data_the_proposal_showed() {
    let home = Home::new();
    home.draft(&reading(&["https://rien.invalid"], "https://rien.invalid/"));
    try_add(&home, "Thym").await;
    let proposed = home
        .extensions
        .propose_draft(
            "garden",
            "Suit vos plantes.",
            None,
            &home.extensions.drafting("garden").await,
        )
        .await
        .unwrap();
    try_add(&home, "Inventé").await;
    let proposal = home.proposal(&proposed.proposal).await;
    assert!(proposal.options.contains(&APPROVE_TRIED.to_owned()));
    home.answer(&proposal, APPROVE_TRIED).await.unwrap();
    assert_eq!(home.rows(), 1);
    assert!(!drafts::dir(&home.dirs, "garden").exists());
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
            .press("garden", "add", with, "press-1", version, Giver::Page)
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
