//! A rendez-vous on a fake clock, with a model and a site that count what they receive.

use std::collections::VecDeque;
use std::future::pending;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Instant, SystemTime};
use time::OffsetDateTime;

use assistant_api::extension::MeetingItem;
use assistant_core::extension::ModelNow;
use assistant_engine::ports::agents::{AgentFailure, AgentFuture, AgentRequest, PersonaAgents};
use assistant_engine::ports::clock::{Clock, Wait};
use time::format_description::well_known::Rfc3339;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::super::call::{Call, Outside, World, run};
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
    Waits(Arc<tokio::sync::Notify>, &'static str),
    /// Takes this long, then answers out of the form.
    Slow(Duration),
}

#[derive(Default)]
struct Model {
    asked: Mutex<Vec<AgentRequest>>,
    replies: Mutex<VecDeque<Reply>>,
    now: Mutex<Option<&'static str>>,
    /// Asked as each request starts; what it said, one per request.
    probe: Mutex<Option<Box<dyn Fn() -> bool + Send>>>,
    probed: Mutex<Vec<bool>>,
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
        persona == "coordinator" || persona == "budget"
    }
    fn model(&self, _: &str) -> Option<ModelNow> {
        Some(ModelNow {
            model: self.now.lock().unwrap().unwrap_or("claude-4").to_owned(),
            provider: Some("maison".to_owned()),
            only: false,
        })
    }
    fn run(&self, request: AgentRequest) -> AgentFuture<'_> {
        self.asked.lock().unwrap().push(request);
        if let Some(probe) = self.probe.lock().unwrap().as_ref() {
            self.probed.lock().unwrap().push(probe());
        }
        let reply = self.replies.lock().unwrap().pop_front();
        Box::pin(async move {
            match reply {
                None => Ok(GOOD.to_owned()),
                Some(Reply::Says(text)) => Ok(text.to_owned()),
                Some(Reply::Fails) => Err(AgentFailure::Unavailable),
                Some(Reply::Waits(go, text)) => {
                    go.notified().await;
                    Ok(text.to_owned())
                }
                Some(Reply::Slow(time)) => {
                    tokio::time::sleep(time).await;
                    Ok("no".to_owned())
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
        home.engine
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
// Then the run goes on from what was kept, without collecting again, and the request that never
//   answered is made a second time
#[tokio::test]
async fn a_stop_after_the_collection_is_taken_up_from_it() {
    let mut rdv = Rdv::new(true).await;
    rdv.model.then(Reply::Waits(Arc::default(), GOOD));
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
// Then he is told it is already running, and the page shows what was last published
#[tokio::test]
async fn two_runs_never_overlap() {
    let rdv = Rdv::new(true).await;
    assert_eq!(rdv.run().await, Ok(Outcome::Published));
    let shown = rdv.editions().await;
    rdv.feed.set(Some("gamma\n"));
    let go = Arc::new(tokio::sync::Notify::new());
    rdv.model.then(Reply::Waits(Arc::clone(&go), GOOD));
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

// Given a rendez-vous whose data file does not open
// When the owner launches it
// Then the page says why nothing ran
#[tokio::test]
async fn a_launch_that_cannot_start_is_told_on_the_page() {
    let rdv = Rdv::new(true).await;
    let data = rdv.home.extensions.data("garden");
    std::fs::remove_file(&data).unwrap();
    std::fs::create_dir(&data).unwrap();
    rdv.home.extensions.launch("garden", "digest").unwrap();
    until(|| !rdv.item().running).await;
    let trouble = rdv.item().trouble.expect("the page is told");
    assert!(trouble.contains("données"), "{trouble}");
}

// Given a collection a stop left with its answer not yet published
// When the owner launches it and the extension is suspended before it starts, then it serves again
// Then the page says why, and the clock's next run publishes as if nothing had happened
#[tokio::test]
async fn a_launch_refused_at_the_start_is_told_on_the_page_and_leaves_the_data() {
    let rdv = Rdv::new(true).await;
    rdv.home.extensions.die(Dies::BeforeAfter);
    assert!(rdv.run().await.is_err());
    let stored = || {
        Data::existing(&rdv.home.extensions.data("garden"))
            .unwrap()
            .meeting("digest")
            .unwrap()
    };
    let before = stored();
    rdv.home.extensions.launch("garden", "digest").unwrap();
    rdv.home
        .engine
        .suspend_extension("garden", 1, "test")
        .await
        .unwrap();
    until(|| !rdv.item().running).await;
    assert!(rdv.item().trouble.is_some());
    let after = stored();
    assert_eq!(
        (after.stage, after.waiting, after.trouble),
        (before.stage, before.waiting, before.trouble)
    );
    *rdv.home.extensions.dies.lock().unwrap() = None;
    rdv.home.extensions.retry("garden").await.unwrap();
    let said = rdv.home.extensions.fired("garden", "digest").await;
    assert_eq!(said.as_deref(), Ok("Publié."));
    assert_eq!(rdv.editions().await, [FIRST]);
    assert_eq!(rdv.item().trouble, None);
}

// Given a launched run waiting for its model
// When the extension is removed, then installed again once the run is over
// Then the new installation is told nothing of it
#[tokio::test]
async fn a_new_installation_is_not_told_of_a_run_launched_before_it() {
    let rdv = Rdv::new(true).await;
    let go = Arc::new(tokio::sync::Notify::new());
    rdv.model.then(Reply::Waits(Arc::clone(&go), GOOD));
    rdv.home.extensions.launch("garden", "digest").unwrap();
    until(|| rdv.model.calls() == 1).await;
    remove(&rdv).await;
    go.notify_one();
    until(|| {
        rdv.home
            .extensions
            .running_meetings
            .lock()
            .unwrap()
            .is_empty()
    })
    .await;
    rdv.home.approve(veille(&rdv.feed.origin, "v1", true)).await;
    assert_eq!(rdv.item().trouble, None);
}

// Given a rendez-vous that told why it could not start
// When the extension is removed and installed again
// Then the new installation is told nothing of it
#[tokio::test]
async fn a_removal_forgets_why_a_launch_did_not_run() {
    let rdv = Rdv::new(true).await;
    let data = rdv.home.extensions.data("garden");
    std::fs::remove_file(&data).unwrap();
    std::fs::create_dir(&data).unwrap();
    rdv.home.extensions.launch("garden", "digest").unwrap();
    until(|| !rdv.item().running).await;
    std::fs::remove_dir(&data).unwrap();
    remove(&rdv).await;
    rdv.home.approve(veille(&rdv.feed.origin, "v1", true)).await;
    assert_eq!(rdv.item().trouble, None);
}

async fn remove(rdv: &Rdv) {
    let id = rdv.home.extensions.propose_removal("garden").await.unwrap();
    let card = rdv.home.engine.card(&id).unwrap().unwrap();
    rdv.home.answer(&card, APPROVE).await;
}

// Given a run of version 1 waiting for its model
// When the owner approves a version 2 that no longer reads one of its addresses
// Then the run ends without `after`, and what it collected is given to version 2 at its next run
#[tokio::test]
async fn a_run_overtaken_by_a_new_version_ends_without_publishing() {
    let rdv = Rdv::new(true).await;
    let go = Arc::new(tokio::sync::Notify::new());
    rdv.model.then(Reply::Waits(Arc::clone(&go), GOOD));
    rdv.home.extensions.launch("garden", "digest").unwrap();
    until(|| rdv.model.calls() == 1).await;
    let feed = Feed::new("gamma\n").await;
    rdv.home.approve(veille(&feed.origin, "v2", true)).await;
    go.notify_one();
    until(|| !rdv.item().running).await;
    assert!(rdv.editions().await.is_empty());
    assert_eq!(rdv.item().waiting, 1);
    assert_eq!(rdv.run().await, Ok(Outcome::Published));
    assert_eq!(
        rdv.editions().await,
        ["v2 seen=alpha,beta,gamma picked=alpha trouble=no"]
    );
}

// Given a run waiting for its model
// When the owner removes the extension, keeping its data aside, and installs it again
// Then the old run writes nothing in the new installation
#[tokio::test]
async fn a_run_of_a_removed_installation_writes_nothing() {
    let rdv = Rdv::new(true).await;
    let go = Arc::new(tokio::sync::Notify::new());
    rdv.model.then(Reply::Waits(Arc::clone(&go), GOOD));
    rdv.home.extensions.launch("garden", "digest").unwrap();
    until(|| rdv.model.calls() == 1).await;
    let id = rdv.home.extensions.propose_removal("garden").await.unwrap();
    let card = rdv.home.engine.card(&id).unwrap().unwrap();
    rdv.home.answer(&card, APPROVE).await;
    rdv.home.approve(veille(&rdv.feed.origin, "v1", true)).await;
    go.notify_one();
    until(|| !rdv.item().running).await;
    assert!(rdv.editions().await.is_empty());
    let item = rdv.item();
    assert_eq!(
        (item.last_at, item.published_at, item.waiting),
        (None, None, 0)
    );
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
            "« Veille du matin » : 1 essai, 1 appel au modèle. Dernier essai, sans vos données : le modèle a répondu et le résultat a été publié dans les données d’essai."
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

/// The digest whose feed wants a secret: what it reads there is the owner's.
fn keyed(origin: &str, then: &str) -> Files {
    let mut files = veille(origin, "v1", true);
    let toml = files["extension.toml"]
        .replace(
            &format!("fetch = [\"{origin}\"]\n"),
            &format!("fetch = [\"{origin}\", \"{then}\"]\n[reach.headers.\"{origin}\"]\nAuthorization = \"Bearer {{secret:cle}}\"\n"),
        )
        .replace(
            "instruction = \"Pick",
            "persona = \"budget\"\ninstruction = \"Pick",
        );
    files.insert("extension.toml".into(), toml);
    let program = files[PROGRAM].replace(
        "def publish(seen, answer, trouble):\n",
        &format!("def publish(seen, answer, trouble):\n    try:\n        fetch(\"{then}/after\")\n    except OSError:\n        pass\n"),
    );
    files.insert(PROGRAM.into(), program);
    files
}

fn trial_home() -> (Home, Arc<Model>) {
    let clock = Arc::new(FakeClock(Mutex::new(instant("2026-03-02T05:00:00Z"))));
    let home = Home::with_clock(clock as Arc<dyn Clock>);
    let model = Arc::new(Model::default());
    home.extensions
        .set_agents(Arc::clone(&model) as Arc<dyn PersonaAgents>);
    (home, model)
}

fn allow(home: &Home, pairs: &[(&str, Option<&str>)]) {
    let mut state = drafts::Trial::default();
    for (origin, secret) in pairs {
        state.allowed.add(origin, *secret);
    }
    drafts::keep_trial(&home.dirs, "garden", &state).unwrap();
}

async fn attempt(home: &Home, more: Value) -> String {
    let mut args = json!({"id": "garden", "call": "digest"});
    args.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    crate::extensions::tools::attempted(&home.extensions, args)
        .await
        .unwrap()
}

// Given a blank trial whose `before` reads a source shown a secret
// When the run goes on to the model of a persona nobody approved, then to `after`
// Then neither that model nor a new address receives anything
#[tokio::test]
async fn a_private_read_in_a_blank_trial_holds_for_the_rest_of_the_run() {
    let (home, model) = trial_home();
    let feed = Feed::new("alpha\n").await;
    let other = Feed::new("x\n").await;
    let _key = crate::vault::install_test_key(&home.dirs.config_dir);
    crate::secrets::set(&home.dirs.config_dir, "cle", "value").unwrap();
    home.draft(&keyed(&feed.origin, &other.origin));
    allow(&home, &[(&feed.origin, Some("cle")), (&other.origin, None)]);
    let said = attempt(&home, json!({"blank": true})).await;
    assert_eq!(feed.hits.load(Ordering::SeqCst), 1, "{said}");
    assert_eq!(model.calls(), 0, "{said}");
    assert_eq!(other.hits.load(Ordering::SeqCst), 0, "{said}");
}

// Given a draft tried eleven times, its trial data begun again each time
// When the card is made
// Then the model was asked ten times in the day, and the card says how many trials and requests
#[tokio::test]
async fn trials_ask_a_model_ten_times_a_day_at_most_and_the_card_counts_them() {
    let (home, model) = trial_home();
    let feed = Feed::new("alpha\n").await;
    let mut files = veille(&feed.origin, "v1", true);
    files.insert(
        "tests/once.json".into(),
        r#"{"title": "Une matinée", "steps": [{"call": "page", "expect": {"shows": "Veille"}}]}"#
            .into(),
    );
    home.draft(&files);
    allow(&home, &[(&feed.origin, None)]);
    let mut last = String::new();
    for _ in 0..11 {
        last = attempt(&home, json!({"reset": true})).await;
    }
    assert_eq!(model.calls(), 10);
    assert!(last.contains("10 appels"), "{last}");
    let proposed = home
        .extensions
        .propose_draft(
            "garden",
            "Une veille.",
            crate::extensions::proposal::By::Owner,
        )
        .await
        .unwrap();
    let card = home.extensions.card(&proposed.card_id).unwrap().unwrap();
    assert!(
        card.evidence.rehearsals[0]
            .starts_with("« Veille du matin » : 11 essais, 10 appels au modèle. Dernier essai, sans vos données : "),
        "{:?}",
        card.evidence.rehearsals
    );
}

// Given a rendez-vous paused while its model is asked
// When the answer is malformed, or Bosco stops and starts again
// Then nothing is asked again until he launches it himself
#[tokio::test]
async fn a_pause_holds_for_the_retry_and_for_what_a_stop_left() {
    let rdv = Rdv::new(true).await;
    let go = Arc::new(tokio::sync::Notify::new());
    rdv.model.then(Reply::Waits(Arc::clone(&go), "no"));
    rdv.home.extensions.launch("garden", "digest").unwrap();
    until(|| rdv.model.calls() == 1).await;
    rdv.home
        .extensions
        .pause("garden", "digest", true)
        .await
        .unwrap();
    go.notify_one();
    until(|| !rdv.item().running).await;
    // Launched by hand, the pause lets it pass: the retry is its own.
    assert_eq!(rdv.model.calls(), 2);

    let mut rdv = Rdv::new(true).await;
    rdv.model.then(Reply::Waits(Arc::clone(&go), "no"));
    let extensions = Arc::clone(&rdv.home.extensions);
    let running = tokio::spawn(async move { extensions.meet("garden", "digest").await });
    until(|| rdv.model.calls() == 1).await;
    rdv.home
        .extensions
        .pause("garden", "digest", true)
        .await
        .unwrap();
    go.notify_one();
    let _ = running.await.unwrap();
    assert_eq!(rdv.model.calls(), 1, "no retry under a pause");
    rdv.again();
    Arc::clone(&rdv.home.extensions).take_up_meetings().await;
    assert_eq!(rdv.model.calls(), 1, "nothing taken up under a pause");

    let mut rdv = Rdv::new(true).await;
    rdv.model.then(Reply::Waits(Arc::default(), GOOD));
    let extensions = Arc::clone(&rdv.home.extensions);
    let running = tokio::spawn(async move { extensions.meet("garden", "digest").await });
    until(|| rdv.model.calls() == 1).await;
    rdv.home
        .extensions
        .pause("garden", "digest", true)
        .await
        .unwrap();
    running.abort();
    let _ = running.await;
    rdv.again();
    Arc::clone(&rdv.home.extensions).take_up_meetings().await;
    assert_eq!(rdv.model.calls(), 1, "a stop during a request");
}

// Given the day's requests spent, then the clock moved to the next day and back
// When it runs again
// Then the day it comes back to has nothing more to give
#[tokio::test]
async fn a_clock_set_back_gives_no_more_requests() {
    let rdv = Rdv::new(true).await;
    let line = |n: usize| rdv.feed.set(Some(&format!("line{n}\n")));
    for n in 0..6 {
        line(n);
        let _ = rdv.run().await.unwrap();
    }
    rdv.at("2026-03-03T05:00:00Z");
    line(6);
    let _ = rdv.run().await.unwrap();
    assert_eq!(rdv.model.calls(), 7);
    rdv.at("2026-03-02T05:00:00Z");
    line(7);
    let _ = rdv.run().await.unwrap();
    assert_eq!(rdv.model.calls(), 7);
}

// Given a collection waiting for the model
// When the next collection fails, and the one after succeeds
// Then each run publishes under a number of its own
#[tokio::test]
async fn a_failed_collection_takes_its_own_number() {
    let rdv = Rdv::new(true).await;
    rdv.model.then(Reply::Fails);
    let _ = rdv.run().await.unwrap();
    rdv.feed.set(None);
    rdv.model.then(Reply::Fails);
    let _ = rdv.run().await.unwrap();
    rdv.feed.set(Some("gamma\n"));
    assert_eq!(rdv.run().await, Ok(Outcome::Published));
    assert_eq!(
        rdv.editions().await.last().unwrap(),
        "v1 seen=alpha,beta,gamma picked=alpha trouble=no"
    );
}

// Given a collection the model never answered
// When a run finds nothing new, and a later one has nothing new and nothing waiting
// Then the first gives the model what waited, the second asks nobody
#[tokio::test]
async fn what_waits_is_asked_again_even_with_nothing_new() {
    let rdv = Rdv::new(true).await;
    rdv.model.then(Reply::Fails);
    let _ = rdv.run().await.unwrap();
    assert_eq!(rdv.run().await, Ok(Outcome::Published));
    assert_eq!(rdv.model.calls(), 2);
    assert_eq!(rdv.run().await, Ok(Outcome::Nothing));
    assert_eq!(rdv.model.calls(), 2);
}

// Given rendez-vous due at 07:30 in Paris
// When the owner's zone becomes Tokyo's
// Then the next one is 07:30 there; the same zone set again keeps one already due
#[tokio::test]
async fn a_new_zone_moves_the_next_hour_at_once() {
    let rdv = Rdv::new(true).await;
    rdv.home.engine.set_owner_zone("Asia/Tokyo").await.unwrap();
    assert_eq!(
        rdv.item().next_at.as_deref(),
        Some("2026-03-03T07:30:00+09:00")
    );
    rdv.at("2026-03-05T08:00:00Z");
    rdv.home.engine.set_owner_zone("Asia/Tokyo").await.unwrap();
    assert!(rdv.claimed().await.is_some());
}

// Given a model that is slow and answers out of the form
// When it is asked twice
// Then both requests and the two programs together fit under the lease of the firing
#[tokio::test]
async fn a_whole_run_fits_under_its_lease() {
    let rdv = Rdv::new(true).await;
    rdv.model.then(Reply::Slow(Duration::from_millis(1_200)));
    let _ = rdv.run().await.unwrap();
    let asked = rdv.model.asked.lock().unwrap().clone();
    let programs = Duration::from_secs(2 * 180);
    assert!(asked[0].timeout + programs <= crate::delegation::TURN_TIMEOUT);
    assert!(asked[1].timeout + Duration::from_secs(1) <= asked[0].timeout);
}

// Given a program that catches the failure of its source and returns nothing
// When it runs
// Then the page still names the source, and `after` is told when there is something to publish
#[tokio::test]
async fn a_source_that_failed_is_named_whatever_the_program_says() {
    let rdv = Rdv::new(true).await;
    let mut files = veille(&rdv.feed.origin, "v1", true);
    let program = files[PROGRAM].replace(
        "    for line in fetch",
        &format!(
            "    try:\n        fetch(\"{}/news\")\n    except OSError:\n        return None\n    for line in fetch",
            rdv.feed.origin
        ),
    );
    files.insert(PROGRAM.into(), program);
    rdv.home.approve(files).await;
    rdv.feed.set(None);
    let outcome = rdv.run().await.unwrap();
    let site = rdv.feed.origin.trim_start_matches("http://").to_owned();
    let said = rdv.item().trouble.unwrap_or_default();
    assert!(
        said.starts_with("Pas de réponse de ") && said.contains(&site),
        "{said:?} {outcome:?}"
    );
}

// Given a view read again every six hours that counts what was collected
// When a run collects and stops before publishing
// Then the next opening shows the new count, not the one it had kept
#[tokio::test]
async fn what_is_collected_drops_the_kept_views() {
    let rdv = Rdv::new(true).await;
    let mut files = veille(&rdv.feed.origin, "v1", true);
    let toml =
        files["extension.toml"].replace("place = \"bar\"\n", "place = \"bar\"\nevery = \"6h\"\n");
    files.insert("extension.toml".into(), toml);
    let program = files[PROGRAM].replace(
        "str(len(rows))",
        "str(sql(\"SELECT count(*) AS n FROM news\")[0][\"n\"])",
    );
    files.insert(PROGRAM.into(), program);
    rdv.home.approve(files).await;
    let summary = async |rdv: &Rdv| {
        let shown = rdv
            .home
            .extensions
            .view("garden", "page", &Map::new(), false)
            .await
            .unwrap();
        shown.display.unwrap().summary
    };
    assert_eq!(summary(&rdv).await, "0");
    rdv.home.extensions.die(Dies::BeforeAfter);
    assert!(rdv.run().await.is_err());
    assert_eq!(summary(&rdv).await, "2");
}

// Given a digest in service
// When a new version changes its program only, then renames its rendez-vous
// Then the card and Telegram say the first, and show the second as removed and added
#[tokio::test]
async fn the_card_and_telegram_say_a_changed_program_and_a_renamed_rendez_vous() {
    const CHANGED: &str = "Le programme que ce rendez-vous lance seul a changé.";
    let rdv = Rdv::new(true).await;
    let read = |card: &CardItem| {
        let seen = rdv.home.extensions.card(&card.id).unwrap().unwrap();
        let text = crate::telegram::extension_text(&rdv.home.engine, card);
        (seen, text)
    };
    let card = rdv
        .home
        .propose(Some(veille(&rdv.feed.origin, "v2", true)), &[APPROVE])
        .await;
    let (seen, text) = read(&card);
    let warned = |all: &assistant_api::extension::ExtensionCard| {
        all.abilities.iter().any(|a| a.text == CHANGED && a.warn)
    };
    assert!(warned(&seen), "{:?}", seen.abilities);
    assert!(text.contains(CHANGED), "{text}");
    rdv.home.answer(&card, APPROVE).await;

    // Renamed and nothing else: one sentence, and no right said to come or go.
    let mut renamed = veille(&rdv.feed.origin, "v2", true);
    let toml = renamed["extension.toml"].replace("meetings.digest", "meetings.matin");
    renamed.insert("extension.toml".into(), toml.clone());
    let card = rdv.home.propose(Some(renamed.clone()), &[APPROVE]).await;
    let (seen, text) = read(&card);
    let now = "Le rendez-vous « digest » s’appelle maintenant « matin ». Il repart de zéro : une pause ou une collecte en attente ne suit pas.";
    assert!(
        seen.abilities.iter().any(|a| a.text == now),
        "{:?}",
        seen.abilities
    );
    assert_eq!(
        (seen.added, seen.dropped),
        (Vec::<String>::new(), Vec::<String>::new())
    );
    assert!(text.contains(now), "{text}");
    assert!(
        !text.contains("Elle ne pourra plus") && !text.contains("en plus de"),
        "{text}"
    );

    // Renamed with another instruction: the same words are neither won nor lost, the clock still
    // starts again and what it does is said to change.
    renamed.insert(
        "extension.toml".into(),
        toml.replace("Pick the lines", "Send the lines"),
    );
    let card = rdv.home.propose(Some(renamed), &[APPROVE]).await;
    let (seen, text) = read(&card);
    let does = "changer ce que fait le rendez-vous « Veille du matin »";
    assert!(seen.abilities.iter().any(|a| a.text == now && a.warn));
    assert_eq!(seen.added, [does]);
    assert_eq!(seen.dropped, Vec::<String>::new());
    assert!(text.contains(now) && text.contains(does), "{text}");
    assert!(!text.contains("Elle ne pourra plus"), "{text}");
}

// Given a digest and the model its persona has today
// When its card, its Telegram text and its page are read, then the persona's model changes
// Then each names the model and its provider, and the page the new one without any card
#[tokio::test]
async fn the_model_that_reads_is_named_as_configured_now() {
    let rdv = Rdv::new(true).await;
    let card = rdv
        .home
        .propose(Some(veille(&rdv.feed.origin, "v2", true)), &[APPROVE])
        .await;
    let said = "Le modèle du Coordinateur, aujourd’hui claude-4 (chez maison), lit alors ce qu’elle a collecté";
    let seen = rdv.home.extensions.card(&card.id).unwrap().unwrap();
    assert!(
        seen.abilities.iter().any(|a| a.text.starts_with(said)),
        "{:?}",
        seen.abilities
    );
    let text = crate::telegram::extension_text(&rdv.home.engine, &card);
    assert!(text.contains(said), "{text}");
    let now = "Lu par le modèle du Coordinateur, aujourd’hui claude-4 (chez maison).";
    assert_eq!(rdv.item().model.as_deref(), Some(now));
    *rdv.model.now.lock().unwrap() = Some("claude-5");
    assert!(rdv.item().model.unwrap().contains("claude-5"));
}

// Given a rendez-vous about to ask its model
// When the request starts
// Then no approval can come in between the check of its rights and that start, and one can while
//   the answer is awaited
#[tokio::test]
async fn the_request_starts_under_the_guard_of_the_version_it_was_checked_on() {
    let rdv = Rdv::new(true).await;
    let extensions = Arc::clone(&rdv.home.extensions);
    *rdv.model.probe.lock().unwrap() = Some(Box::new(move || {
        extensions.locks("garden").file.try_write().is_err()
    }));
    let go = Arc::new(tokio::sync::Notify::new());
    rdv.model.then(Reply::Waits(Arc::clone(&go), GOOD));
    rdv.home.extensions.launch("garden", "digest").unwrap();
    until(|| rdv.model.calls() == 1).await;
    assert_eq!(*rdv.model.probed.lock().unwrap(), [true]);
    until(|| rdv.home.extensions.locks("garden").file.try_write().is_ok()).await;
    go.notify_one();
    until(|| !rdv.item().running).await;
}

/// Refuses the calls whose argument ends in « a ».
struct Half;

impl World for Half {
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

    fn fetch(&mut self, _: &str, _: Option<&str>, _: Instant) -> Outside {
        Ok("\"\"".to_owned())
    }
    fn tool(&mut self, _: &str, args: Map<String, Value>, _: Instant) -> Outside {
        if args["q"].as_str().is_some_and(|q| q.ends_with('a')) {
            Err((assistant_n1_worker::call::Raise::Os, "no".to_owned()))
        } else {
            Ok("1".to_owned())
        }
    }
}

// Given a program that calls a tool twice, the arguments differing only after 200 characters
// When the first fails and the second succeeds
// Then the failure stays known
#[tokio::test(flavor = "multi_thread")]
async fn a_success_takes_off_only_the_failure_of_the_same_request() {
    let files = Files::from([
        (
            "extension.toml".to_owned(),
            "id = \"garden\"\ntitle = \"T\"\napi = 1\n[reach]\nread = [\"demo__find\"]\n[views.page]\nplace = \"bar\"\n".to_owned(),
        ),
        (
            PROGRAM.to_owned(),
            "def page():\n    for end in [\"a\", \"b\"]:\n        try:\n            tool(\"demo__find\", q=\"x\" * 300 + end)\n        except OSError:\n            pass\n".to_owned(),
        ),
    ]);
    let manifest = assistant_core::extension::read("garden", &files).unwrap();
    let home = Home::new();
    let path = home.dirs.data_dir.join("one.sqlite");
    drop(Data::open(&path).unwrap());
    let worker = crate::n1::test_worker().worker().unwrap();
    let call = Call {
        worker: &worker,
        manifest: &manifest,
        source: &files[PROGRAM],
        function: "page",
        args: json!({}),
        now: "2026-12-23T07:30:00+01:00",
        writes: None,
        root: home.dirs.data_dir.clone(),
        until: Instant::now() + super::super::call::PATIENCE,
    };
    let done = run(&call, &path, &mut Half);
    assert_eq!(
        done.silent,
        ["l’outil « find » du serveur demo"],
        "{:?}",
        done.result
    );
    // The time spent before it, waiting for its tools, is not given back.
    let late = Call {
        until: Instant::now(),
        ..call
    };
    assert!(run(&late, &path, &mut Half).result.is_err());
}

// Given a source that only `after` reads, and that is silent
// When the run publishes
// Then the page names it
#[tokio::test]
async fn a_source_that_failed_in_after_is_named() {
    let rdv = Rdv::new(true).await;
    let other = Feed::new("x\n").await;
    let mut files = veille(&rdv.feed.origin, "v1", true);
    let toml = files["extension.toml"].replace(
        &format!("fetch = [\"{}\"]", rdv.feed.origin),
        &format!("fetch = [\"{}\", \"{}\"]", rdv.feed.origin, other.origin),
    );
    files.insert("extension.toml".into(), toml);
    let program = files[PROGRAM].replace(
        "def publish(seen, answer, trouble):\n",
        &format!("def publish(seen, answer, trouble):\n    try:\n        fetch(\"{}/x\")\n    except OSError:\n        pass\n", other.origin),
    );
    files.insert(PROGRAM.into(), program);
    rdv.home.approve(files).await;
    other.set(None);
    let outcome = rdv.run().await.unwrap();
    let site = other.origin.trim_start_matches("http://").to_owned();
    let said = rdv.item().trouble.unwrap_or_default();
    assert!(
        said.starts_with("Pas de réponse de ") && said.contains(&site),
        "{said:?} {outcome:?}"
    );
    assert!(matches!(outcome, Outcome::Trouble(_)));
}

// Given a view of what was collected, already shown
// When `before` has committed and the model has not answered
// Then the next reading shows it
#[tokio::test]
async fn what_a_step_committed_is_shown_while_the_model_answers() {
    let rdv = Rdv::new(true).await;
    let mut files = veille(&rdv.feed.origin, "v1", true);
    let program = files[PROGRAM].replace(
        "str(len(rows))",
        "str(sql(\"SELECT count(*) AS n FROM news\")[0][\"n\"])",
    );
    files.insert(PROGRAM.into(), program);
    rdv.home.approve(files).await;
    let summary = async || {
        let shown = rdv
            .home
            .extensions
            .view("garden", "page", &Map::new(), false)
            .await
            .unwrap();
        shown.display.unwrap().summary
    };
    assert_eq!(summary().await, "0");
    let go = Arc::new(tokio::sync::Notify::new());
    rdv.model.then(Reply::Waits(Arc::clone(&go), GOOD));
    rdv.home.extensions.launch("garden", "digest").unwrap();
    until(|| rdv.model.calls() == 1).await;
    assert_eq!(summary().await, "2");
    go.notify_one();
    until(|| !rdv.item().running).await;
}

// Given a blank trial whose `before` reads a source shown a secret
// When the card is made
// Then it does not say that the trial was without his data
#[tokio::test]
async fn a_trial_that_read_something_private_is_not_said_without_his_data() {
    let (home, _) = trial_home();
    let feed = Feed::new("alpha\n").await;
    let other = Feed::new("x\n").await;
    let _key = crate::vault::install_test_key(&home.dirs.config_dir);
    crate::secrets::set(&home.dirs.config_dir, "cle", "value").unwrap();
    home.draft(&keyed(&feed.origin, &other.origin));
    allow(&home, &[(&feed.origin, Some("cle")), (&other.origin, None)]);
    attempt(&home, json!({"blank": true})).await;
    let came = drafts::trial(&home.dirs, "garden").rehearsed["digest"]
        .came
        .clone();
    assert!(came.starts_with("Dernier essai : "), "{came}");
}

// Given a count of the trials' requests that cannot be read
// When a trial would call a model
// Then it is refused in a sentence, and the count is left as it is
#[tokio::test]
async fn an_unreadable_count_gives_no_more_trial_requests() {
    let (home, model) = trial_home();
    let feed = Feed::new("alpha\n").await;
    home.draft(&veille(&feed.origin, "v1", true));
    allow(&home, &[(&feed.origin, None)]);
    let at = drafts::root(&home.dirs).join(".calls-garden.json");
    fs::write(&at, "{\"2026-03-02\": 1").unwrap();
    let said = attempt(&home, json!({})).await;
    assert_eq!(model.calls(), 0, "{said}");
    assert!(
        said.contains("Le compte des appels des essais de cette extension est illisible"),
        "{said}"
    );
    assert_eq!(fs::read_to_string(&at).unwrap(), "{\"2026-03-02\": 1");
}

// Given a run with little time, and the file of its extension held by someone else
// When it starts, or comes back from its model
// Then it gives up at its own deadline instead of waiting on
#[tokio::test]
async fn a_run_waits_for_the_file_no_longer_than_its_own_deadline() {
    let rdv = Rdv::new(true).await;
    rdv.home
        .extensions
        .set_budget(Duration::from_millis(1_500), Duration::from_millis(100));
    let bounded = async |run: tokio::task::JoinHandle<Result<Outcome, String>>| {
        let ended = tokio::time::timeout(Duration::from_secs(6), run).await;
        ended.expect("it waits past its deadline").unwrap()
    };
    let start = |rdv: &Rdv| {
        let extensions = Arc::clone(&rdv.home.extensions);
        tokio::spawn(async move { extensions.meet("garden", "digest").await })
    };
    let held = rdv.home.extensions.locks("garden").file.write_owned().await;
    let said = bounded(start(&rdv)).await.unwrap_err();
    assert!(said.contains("occupée trop longtemps"), "{said}");
    assert_eq!(rdv.feed.hits.load(Ordering::SeqCst), 0);
    drop(held);

    let go = Arc::new(tokio::sync::Notify::new());
    rdv.model.then(Reply::Waits(Arc::clone(&go), GOOD));
    let run = start(&rdv);
    until(|| rdv.model.calls() == 1).await;
    let held = rdv.home.extensions.locks("garden").file.write_owned().await;
    go.notify_one();
    let said = bounded(run).await.unwrap_err();
    assert!(said.contains("occupée trop longtemps"), "{said}");
    drop(held);
    assert!(rdv.editions().await.is_empty());
}

mod messages;
