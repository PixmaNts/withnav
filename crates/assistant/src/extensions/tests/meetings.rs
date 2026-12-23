//! A rendez-vous on a fake clock, with a model and a site that count what they receive.

use std::collections::VecDeque;
use std::future::pending;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Instant, SystemTime};

use assistant_api::extension::MeetingItem;
use assistant_engine::ports::agents::{AgentFailure, AgentFuture, AgentRequest, PersonaAgents};
use assistant_engine::ports::clock::{Clock, Wait};
use time::format_description::well_known::Rfc3339;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::super::meetings::Dies;
use super::*;

struct FakeClock(Mutex<SystemTime>);

impl Clock for FakeClock {
    fn now(&self) -> SystemTime {
        *self.0.lock().unwrap()
    }
    fn wait_until(&self, _: SystemTime) -> Wait<'_> {
        Box::pin(pending())
    }
    fn monotonic_now(&self) -> Instant {
        Instant::now()
    }
    fn wait_until_monotonic(&self, _: Instant) -> Wait<'_> {
        Box::pin(pending())
    }
}

fn instant(text: &str) -> SystemTime {
    let at = OffsetDateTime::parse(text, &Rfc3339).unwrap();
    SystemTime::UNIX_EPOCH + Duration::from_secs(u64::try_from(at.unix_timestamp()).unwrap())
}

/// What the fake model does with the next request.
enum Reply {
    Says(&'static str),
    Fails,
    /// Waits until the test lets go, then answers.
    Waits(Arc<tokio::sync::Notify>),
}

#[derive(Default)]
struct Model {
    asked: Mutex<Vec<AgentRequest>>,
    replies: Mutex<VecDeque<Reply>>,
}

impl Model {
    fn then(&self, reply: Reply) {
        self.replies.lock().unwrap().push_back(reply);
    }
    fn calls(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
    fn data(&self, call: usize) -> String {
        self.asked.lock().unwrap()[call].data.clone()
    }
}

const GOOD: &str = r#"{"picked": ["alpha"]}"#;

impl PersonaAgents for Model {
    fn serves(&self, persona: &str) -> bool {
        persona == "coordinator"
    }
    fn run(&self, request: AgentRequest) -> AgentFuture<'_> {
        self.asked.lock().unwrap().push(request);
        let reply = self.replies.lock().unwrap().pop_front();
        Box::pin(async move {
            match reply {
                None => Ok(GOOD.to_owned()),
                Some(Reply::Says(text)) => Ok(text.to_owned()),
                Some(Reply::Fails) => Err(AgentFailure::Unavailable),
                Some(Reply::Waits(go)) => {
                    go.notified().await;
                    Ok(GOOD.to_owned())
                }
            }
        })
    }
}

/// A feed of lines that counts its readers; `None` answers with an error.
struct Feed {
    origin: String,
    lines: Arc<Mutex<Option<String>>>,
    hits: Arc<AtomicUsize>,
}

impl Feed {
    async fn new(lines: &str) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let lines = Arc::new(Mutex::new(Some(lines.to_owned())));
        let hits = Arc::new(AtomicUsize::new(0));
        let (body, count) = (Arc::clone(&lines), Arc::clone(&hits));
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::SeqCst);
                let mut asked = vec![0; 4_096];
                let _ = stream.read(&mut asked).await;
                let answer = match body.lock().unwrap().clone() {
                    None => "HTTP/1.1 500 No\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                        .to_owned(),
                    Some(body) => format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    ),
                };
                let _ = stream.write_all(answer.as_bytes()).await;
            }
        });
        Self {
            origin,
            lines,
            hits,
        }
    }
    fn set(&self, lines: Option<&str>) {
        *self.lines.lock().unwrap() = lines.map(str::to_owned);
    }
}

/// The digest: new lines of the feed, the model picks, each publication is one line of the page.
fn veille(origin: &str, mark: &str, model: bool) -> Files {
    let ask = if model {
        "[meetings.digest.model]\ninstruction = \"Pick the lines that matter.\"\nanswer = { picked = [\"string\"] }\n"
    } else {
        ""
    };
    Files::from([
        (
            "extension.toml".to_owned(),
            format!(
                "id = \"garden\"\ntitle = \"Veille\"\napi = 1\n[reach]\nfetch = [\"{origin}\"]\n[views.page]\nplace = \"bar\"\n[meetings.digest]\ntitle = \"Veille du matin\"\nat = \"07:30\"\nbefore = \"gather\"\nafter = \"publish\"\n{ask}"
            ),
        ),
        (
            "schema.sql".to_owned(),
            "-- step 1\nCREATE TABLE news(line TEXT PRIMARY KEY);\nCREATE TABLE edition(id INTEGER PRIMARY KEY, text TEXT NOT NULL);\n".to_owned(),
        ),
        (
            "main.py".to_owned(),
            format!(
                "def gather():\n    new = []\n    for line in fetch(\"{origin}/news\").splitlines():\n        if sql(\"INSERT OR IGNORE INTO news VALUES(?)\", line):\n            new.append(line)\n    return new or None\n\ndef publish(seen, answer, trouble):\n    lines = [line for part in seen for line in part]\n    picked = answer[\"picked\"] if answer else []\n    sql(\"INSERT INTO edition(text) VALUES(?)\", \"{mark} seen=\" + \",\".join(lines) + \" picked=\" + \",\".join(picked) + \" trouble=\" + (\"yes\" if trouble else \"no\"))\n\ndef page():\n    rows = sql(\"SELECT text FROM edition ORDER BY id\")\n    return {{\"title\": \"Veille\", \"summary\": str(len(rows)), \"blocks\": [{{\"type\": \"list\", \"items\": [{{\"title\": r[\"text\"]}} for r in rows]}}]}}\n"
            ),
        ),
    ])
}

struct Rdv {
    home: Home,
    clock: Arc<FakeClock>,
    model: Arc<Model>,
    feed: Feed,
}

impl Rdv {
    /// Approved on 2026-03-02 at 06:00 in Paris, before the first rendez-vous.
    async fn new(model_step: bool) -> Self {
        let clock = Arc::new(FakeClock(Mutex::new(instant("2026-03-02T05:00:00Z"))));
        let home = Home::with_clock(Arc::clone(&clock) as Arc<dyn Clock>);
        let model = Arc::new(Model::default());
        home.extensions
            .set_agents(Arc::clone(&model) as Arc<dyn PersonaAgents>);
        let feed = Feed::new("alpha\nbeta\n").await;
        home.approve(veille(&feed.origin, "v1", model_step)).await;
        Self {
            home,
            clock,
            model,
            feed,
        }
    }

    fn at(&self, text: &str) {
        *self.clock.0.lock().unwrap() = instant(text);
    }

    async fn run(&self) -> Result<Outcome, String> {
        self.home.extensions.meet("garden", "digest").await
    }

    /// What the page lists: one line per publication.
    async fn editions(&self) -> Vec<String> {
        let shown = self
            .home
            .extensions
            .view("garden", "page", &Map::new(), true)
            .await
            .unwrap();
        assert_eq!(shown.error, None);
        let blocks = shown
            .display
            .map(|display| display.blocks)
            .unwrap_or_default();
        blocks
            .into_iter()
            .flat_map(|block| match block {
                Block::List(list) => list.items.into_iter().map(|item| item.title).collect(),
                _ => Vec::new(),
            })
            .collect()
    }

    fn item(&self) -> MeetingItem {
        let items = self.home.extensions.list().unwrap();
        items[0].meetings[0].clone()
    }

    /// Bosco starts again on the same files, with the same model.
    fn again(&mut self) {
        let worker = crate::n1::test_worker().worker();
        let again = Arc::new(Extensions::new(
            &self.home.dirs,
            self.home.engine.clone(),
            worker,
        ));
        again.set_agents(Arc::clone(&self.model) as Arc<dyn PersonaAgents>);
        self.home
            .engine
            .set_extensions(Arc::new(Port(Arc::downgrade(&again))));
        self.home.extensions = again;
    }

    async fn claimed(&self) -> Option<assistant_engine::ClaimedMission> {
        self.home
            .engine
            .claim_due_mission(Duration::from_secs(600))
            .await
            .unwrap()
    }
}

const FIRST: &str = "v1 seen=alpha,beta picked=alpha trouble=no";

async fn until(mut done: impl FnMut() -> bool) {
    for _ in 0..600 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("it never happened");
}

// Given an approved digest
// When its rendez-vous runs, then runs again with nothing new
// Then the model is asked once, without any tool, on what was collected, and the second run ends
//   before the model and publishes nothing
#[tokio::test]
async fn a_run_collects_asks_once_and_publishes_and_an_empty_one_asks_nobody() {
    let rdv = Rdv::new(true).await;
    assert_eq!(rdv.run().await, Ok(Outcome::Published));
    assert_eq!(rdv.editions().await, [FIRST]);
    assert_eq!(rdv.model.calls(), 1);
    assert!(rdv.model.data(0).contains("beta"), "{}", rdv.model.data(0));
    let request = rdv.model.asked.lock().unwrap()[0].clone();
    assert!(request.goal.contains("Pick the lines that matter."));
    assert!(request.goal.contains("picked"), "{}", request.goal);
    assert_eq!(request.persona, "coordinator");
    assert!(request.max_output_tokens <= 4_000 && request.max_answer_bytes <= 16 << 10);
    assert_eq!(rdv.run().await, Ok(Outcome::Nothing));
    assert_eq!(
        (rdv.model.calls(), rdv.feed.hits.load(Ordering::SeqCst)),
        (1, 2)
    );
    assert_eq!(rdv.editions().await, [FIRST]);
    let item = rdv.item();
    assert_eq!((item.trouble, item.waiting), (None, 0));
    assert!(item.last_at.is_some() && item.published_at.is_some());
}

// Given a rendez-vous without a model step
// When it runs
// Then what was collected is published with no answer and no trouble, and no model is asked
#[tokio::test]
async fn a_run_without_a_model_step_publishes_what_it_collected() {
    let rdv = Rdv::new(false).await;
    assert_eq!(rdv.run().await, Ok(Outcome::Published));
    assert_eq!(
        rdv.editions().await,
        ["v1 seen=alpha,beta picked= trouble=no"]
    );
    assert_eq!(rdv.model.calls(), 0);
}

// Given a model that is out of reach at the first run
// When the run ends, and the next one collects a new line
// Then the failure is published and said, what was collected waits, and the next run is given
//   both collections
#[tokio::test]
async fn a_failed_model_loses_nothing() {
    let rdv = Rdv::new(true).await;
    rdv.model.then(Reply::Fails);
    let outcome = rdv.run().await.unwrap();
    assert!(
        matches!(&outcome, Outcome::Trouble(why) if why.contains("modèle")),
        "{outcome:?}"
    );
    assert_eq!(
        rdv.editions().await,
        ["v1 seen=alpha,beta picked= trouble=yes"]
    );
    let item = rdv.item();
    assert!(item.trouble.unwrap().contains("Le modèle n’a pas répondu"));
    assert_eq!(item.waiting, 1);
    rdv.feed.set(Some("gamma\n"));
    assert_eq!(rdv.run().await, Ok(Outcome::Published));
    assert_eq!(
        rdv.editions().await[1],
        "v1 seen=alpha,beta,gamma picked=alpha trouble=no"
    );
    assert_eq!((rdv.item().waiting, rdv.item().trouble), (0, None));
}

// Given a model that answers out of the form once, then twice in a row
// When each run is made
// Then the first is asked again and published, the second gives up after two requests, says so and
//   keeps what was collected
#[tokio::test]
async fn a_malformed_answer_is_asked_again_once() {
    let rdv = Rdv::new(true).await;
    rdv.model.then(Reply::Says("sure, here it is"));
    assert_eq!(rdv.run().await, Ok(Outcome::Published));
    assert_eq!(rdv.model.calls(), 2);
    rdv.feed.set(Some("gamma\n"));
    rdv.model.then(Reply::Says(r#"{"picked": [1]}"#));
    rdv.model.then(Reply::Says(r#"{"picked": [], "extra": 1}"#));
    assert!(matches!(rdv.run().await, Ok(Outcome::Trouble(_))));
    assert_eq!(rdv.model.calls(), 4);
    assert!(rdv.item().trouble.unwrap().contains("hors du format"));
    assert_eq!(rdv.item().waiting, 1);
}

// Given a feed that does not answer
// When the run is made
// Then nothing is published, no model is asked, and the page says the source is silent
#[tokio::test]
async fn a_silent_source_is_said() {
    let rdv = Rdv::new(true).await;
    rdv.feed.set(None);
    assert!(matches!(rdv.run().await, Ok(Outcome::Trouble(_))));
    assert!(
        rdv.item()
            .trouble
            .unwrap()
            .starts_with("La collecte a échoué")
    );
    assert_eq!(rdv.model.calls(), 0);
    assert!(rdv.editions().await.is_empty());
}

// Given Bosco stopped after `before`, while the model was answering
// When it starts again
// Then the run goes on from what was kept, without collecting again
#[tokio::test]
async fn a_stop_after_the_collection_is_taken_up_from_it() {
    let mut rdv = Rdv::new(true).await;
    rdv.model.then(Reply::Waits(Arc::default()));
    let extensions = Arc::clone(&rdv.home.extensions);
    let running = tokio::spawn(async move { extensions.meet("garden", "digest").await });
    until(|| rdv.model.calls() == 1).await;
    running.abort();
    let _ = running.await;
    rdv.again();
    Arc::clone(&rdv.home.extensions).take_up_meetings().await;
    assert_eq!(rdv.editions().await, [FIRST]);
    assert_eq!(
        (rdv.feed.hits.load(Ordering::SeqCst), rdv.model.calls()),
        (1, 2)
    );
}

// Given Bosco stopped after the model's answer was stored, then in the middle of `after`
// When it starts again, twice
// Then `after` runs on the stored answer, the model is not asked again and one edition is written
#[tokio::test]
async fn a_stored_answer_is_never_asked_or_written_twice() {
    for dies in [Dies::BeforeAfter, Dies::DuringAfter] {
        let mut rdv = Rdv::new(true).await;
        rdv.home.extensions.die(dies);
        assert!(rdv.run().await.is_err(), "{dies:?}");
        assert!(rdv.editions().await.is_empty(), "{dies:?}");
        for _ in 0..2 {
            rdv.again();
            Arc::clone(&rdv.home.extensions).take_up_meetings().await;
        }
        assert_eq!(rdv.editions().await, [FIRST], "{dies:?}");
        assert_eq!(rdv.model.calls(), 1, "{dies:?}");
        assert_eq!(rdv.feed.hits.load(Ordering::SeqCst), 1, "{dies:?}");
    }
}

// Given a daily rendez-vous and Bosco asleep for three nights
// When it wakes
// Then one run is due, not three, and the next one is the following morning
#[tokio::test]
async fn hours_missed_asleep_make_one_run() {
    let rdv = Rdv::new(true).await;
    assert_eq!(
        rdv.item().next_at.as_deref(),
        Some("2026-03-02T07:30:00+01:00")
    );
    assert!(rdv.claimed().await.is_none());
    rdv.at("2026-03-05T08:00:00Z");
    let claimed = rdv.claimed().await.unwrap();
    assert_eq!(
        claimed.meeting,
        Some(("garden".to_owned(), "digest".to_owned()))
    );
    assert!(rdv.claimed().await.is_none());
    assert_eq!(
        rdv.item().next_at.as_deref(),
        Some("2026-03-06T07:30:00+01:00")
    );
    assert!(rdv.home.engine.missions(false).unwrap().is_empty());
    assert!(matches!(
        rdv.home.engine.stop_mission(&claimed.mission.id).await,
        Ok(assistant_engine::StopMission::NotActive(_))
    ));
}

// Given a run under way
// When the owner launches it again
// Then he is told it is already running, and the page keeps what it showed
#[tokio::test]
async fn two_runs_never_overlap_and_the_page_keeps_the_old_data() {
    let rdv = Rdv::new(true).await;
    assert_eq!(rdv.run().await, Ok(Outcome::Published));
    let shown = rdv.editions().await;
    rdv.feed.set(Some("gamma\n"));
    let go = Arc::new(tokio::sync::Notify::new());
    rdv.model.then(Reply::Waits(Arc::clone(&go)));
    rdv.home.extensions.launch("garden", "digest").unwrap();
    until(|| rdv.model.calls() == 2).await;
    let why = rdv.home.extensions.launch("garden", "digest").unwrap_err();
    assert!(why.contains("déjà en cours"), "{why}");
    assert!(rdv.item().running);
    let held = rdv
        .home
        .extensions
        .view("garden", "page", &Map::new(), false)
        .await
        .unwrap();
    assert_eq!(held.display.unwrap().summary, shown.len().to_string());
    go.notify_one();
    until(|| !rdv.item().running).await;
    assert_eq!(rdv.editions().await.len(), 2);
}

// Given a run under way on version 1
// When version 2 is approved before the model answers
// Then the run ends with version 1, and the next one is version 2's
#[tokio::test]
async fn a_run_follows_the_version_it_started_with() {
    let rdv = Rdv::new(true).await;
    let go = Arc::new(tokio::sync::Notify::new());
    rdv.model.then(Reply::Waits(Arc::clone(&go)));
    rdv.home.extensions.launch("garden", "digest").unwrap();
    until(|| rdv.model.calls() == 1).await;
    rdv.home.approve(veille(&rdv.feed.origin, "v2", true)).await;
    go.notify_one();
    until(|| !rdv.item().running).await;
    assert_eq!(rdv.editions().await, [FIRST]);
    rdv.feed.set(Some("gamma\n"));
    assert_eq!(rdv.run().await, Ok(Outcome::Published));
    assert!(rdv.editions().await[1].starts_with("v2 "));
}

// Given a paused rendez-vous
// When its hour passes and it is resumed
// Then nothing was due, and nothing missed is run: it starts at its next hour
#[tokio::test]
async fn a_paused_rendez_vous_runs_nothing_until_it_is_resumed() {
    let rdv = Rdv::new(true).await;
    rdv.home
        .extensions
        .pause("garden", "digest", true)
        .await
        .unwrap();
    assert!(rdv.item().paused && rdv.item().next_at.is_none());
    rdv.at("2026-03-04T08:00:00Z");
    assert!(rdv.claimed().await.is_none());
    rdv.home
        .extensions
        .pause("garden", "digest", false)
        .await
        .unwrap();
    assert!(rdv.claimed().await.is_none());
    assert_eq!(
        rdv.item().next_at.as_deref(),
        Some("2026-03-05T07:30:00+01:00")
    );
}

// Given an extension whose removal the owner approves
// When its hour comes
// Then nothing is due and nothing can be launched
#[tokio::test]
async fn a_removed_extension_has_no_rendez_vous_left() {
    let rdv = Rdv::new(true).await;
    let id = rdv.home.extensions.propose_removal("garden").await.unwrap();
    let card = rdv.home.engine.card(&id).unwrap().unwrap();
    rdv.home.answer(&card, APPROVE).await;
    rdv.at("2026-03-05T08:00:00Z");
    assert!(rdv.claimed().await.is_none());
    assert!(rdv.home.extensions.launch("garden", "digest").is_err());
    assert_eq!(rdv.model.calls(), 0);
}

// Given a rendez-vous launched by hand again and again in one day
// When the day's requests to the model are spent
// Then the next run says so without asking, and keeps what it collected
#[tokio::test]
async fn the_requests_to_the_model_are_bounded_by_day() {
    let rdv = Rdv::new(true).await;
    for n in 0..7 {
        rdv.feed.set(Some(&format!("line{n}\n")));
        let _ = rdv.run().await.unwrap();
    }
    assert_eq!(rdv.model.calls(), 6);
    assert!(rdv.item().trouble.unwrap().contains("6 appels"));
    assert_eq!(rdv.item().waiting, 1);
}

// Given a draft with a rendez-vous
// When the Coordinator runs it once in a trial and proposes it
// Then the model was asked once on the trial's data, the owner's data holds nothing of it, and the
//   card says what came of it, what it will do by itself and who reads it
#[tokio::test]
async fn a_trial_runs_it_once_and_the_card_says_what_came_of_it() {
    let clock = Arc::new(FakeClock(Mutex::new(instant("2026-03-02T05:00:00Z"))));
    let home = Home::with_clock(clock as Arc<dyn Clock>);
    let model = Arc::new(Model::default());
    home.extensions
        .set_agents(Arc::clone(&model) as Arc<dyn PersonaAgents>);
    let feed = Feed::new("alpha\n").await;
    let mut files = veille(&feed.origin, "v1", true);
    files.insert(
        "tests/once.json".into(),
        r#"{"title": "Une matinée", "steps": [
              {"call": "digest", "fetch": {"*": "alpha\nbeta\n"}, "answer": {"picked": ["beta"]}},
              {"call": "digest", "fetch": {"*": "alpha\nbeta\n"}, "expect": {"none": true}},
              {"call": "page", "expect": {"shows": "picked=beta"}}]}"#
            .to_owned(),
    );
    home.draft(&files);
    // A feed on this machine: a trial reaches it once the owner allowed that address.
    let mut allowed = drafts::Trial::default();
    allowed.allowed.add(&feed.origin, None);
    drafts::keep_trial(&home.dirs, "garden", &allowed).unwrap();
    let said = crate::extensions::tools::attempted(
        &home.extensions,
        json!({"id": "garden", "call": "digest"}),
    )
    .await
    .unwrap();
    assert!(said.contains("picked"), "{said}");
    assert_eq!(model.calls(), 1);
    let proposed = home
        .extensions
        .propose_draft(
            "garden",
            "Une veille.",
            crate::extensions::proposal::By::Owner,
        )
        .await
        .unwrap();
    assert_eq!(model.calls(), 1);
    let card = home.extensions.card(&proposed.card_id).unwrap().unwrap();
    assert_eq!(card.evidence.tests, ["Une matinée"]);
    assert_eq!(
        card.evidence.rehearsals,
        [
            "« Veille du matin » essayé une fois : le modèle a répondu et le résultat a été publié dans les données d’essai."
        ]
    );
    let said: Vec<&str> = card.abilities.iter().map(|a| a.text.as_str()).collect();
    assert!(
        said.contains(
            &"Se lance seule chaque jour à 07:30 (« Veille du matin »), sans que vous la demandiez."
        ),
        "{said:?}"
    );
    assert!(said.contains(&"Le modèle du Coordinateur lit alors ce qu’elle a collecté, sans aucun outil : ce texte part chez le fournisseur de ce modèle. Au plus 6 appels par jour."), "{said:?}");
}
