//! A restored home sends nothing again (docs/adr/0040-automatic-backups.md), seen through the real
//! store and the real `backup` and `restore` commands: the backup is taken while the source home
//! works, the source then goes on, and the copy is started afterwards. What its first start does
//! before any worker is [`assistant::restored::settle`]; the last test starts the real server.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

#[path = "support/eventually.rs"]
mod eventually;

use assistant::AssistantDirs;
use assistant::grants::Presence;
use assistant::persona_host::PersonaHost;
use assistant::restored;
use assistant_api::web::{CardQuery, RunQuery, TaskItem, TaskQuery};
use assistant_engine::cards::Surface;
use assistant_engine::ports::actuator::{Actuator, ActuatorFuture, EffectClass, EffectOutcome};
use assistant_engine::ports::clock::Clock;
use assistant_engine::ports::tools::{
    PersonaTools, ToolAnswer, ToolDescription, ToolFailure, ToolRequest,
};
use assistant_engine::{
    CardAnswered, Edit, Engine, NewMission, NewTask, NewTimer, NoteSubmitted, Permit, Proposal,
    TaskEdit, TimerCreator, WebhookEvent,
};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

#[path = "support/clock.rs"]
mod clock;
use clock::HandClock;

const BIN: &str = env!("CARGO_BIN_EXE_bosco");

/// An outside service with one tool, `mail/send`. It records every message it receives; the one
/// named `slow` is answered only once the gate opens.
struct Outside {
    received: Mutex<Vec<String>>,
    gate: Semaphore,
}

impl Outside {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            received: Mutex::default(),
            gate: Semaphore::new(0),
        })
    }

    fn received(&self) -> Vec<String> {
        let mut received = self.received.lock().unwrap().clone();
        received.sort();
        received
    }
}

impl Actuator for Outside {
    type Request = ToolRequest;
    type Response = ToolAnswer;
    type Error = ToolFailure;

    fn effect_class(&self, _: &ToolRequest) -> EffectClass {
        EffectClass::NonIdempotent
    }

    fn perform(
        &self,
        _permit: Permit,
        request: ToolRequest,
    ) -> ActuatorFuture<'_, ToolAnswer, ToolFailure> {
        Box::pin(async move {
            let message = request.arguments["message"].as_str().unwrap().to_owned();
            self.received.lock().unwrap().push(message.clone());
            if message == "slow" {
                self.gate.acquire().await.unwrap().forget();
            }
            EffectOutcome::Succeeded(ToolAnswer {
                structured: Some(json!({"ok": true})),
                is_error: false,
            })
        })
    }
}

impl PersonaTools for Outside {
    fn describe(&self, persona: &str, server: &str, name: &str) -> Option<ToolDescription> {
        ((persona, server, name) == ("budget", "mail", "send")).then(ToolDescription::default)
    }
}

fn send_step(message: &str) -> Value {
    json!({"id": "send", "tool": {"server": "mail", "name": "send",
        "arguments": {"message": message},
        "result": {"ok": {"type": "boolean"}}}})
}

fn workflow(id: &str, subscribe: Value, steps: Value) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [subscribe], "limits": {"allowance_s": 60},
        "outputs": {"sent": {"type": "boolean"}}, "steps": steps
    })
}

fn open(home: &Path, clock: &Arc<HandClock>, outside: &Arc<Outside>) -> Engine {
    let dirs = AssistantDirs::under(home).unwrap();
    dirs.create().unwrap();
    let engine = Engine::open_with_clock(dirs.engine_db(), clock.clone()).unwrap();
    engine.set_personas(["budget"]);
    engine.set_tools(outside.clone());
    engine
}

async fn approve(engine: &Engine, definition: Value) {
    let proposed = engine
        .propose_workflow(serde_json::to_vec(&definition).unwrap())
        .await
        .unwrap();
    let Proposal::Proposed { card, .. } = proposed else {
        panic!("workflow was refused: {proposed:?}");
    };
    assert!(matches!(
        engine
            .answer_card(&card.id, &card.binding, "approve", Surface::Web)
            .await
            .unwrap(),
        CardAnswered::Answered(_)
    ));
}

async fn note(engine: &Engine, workflow: &str, text: &str) -> String {
    let submitted = engine
        .run_owner_note(workflow, text, text, None)
        .await
        .unwrap();
    let NoteSubmitted::Started(run) = submitted else {
        panic!("the note was refused");
    };
    run.state.unwrap()
}

/// Approves the card a run waits on.
async fn answer(engine: &Engine) {
    let cards = engine
        .cards(&CardQuery {
            state: Some("pending".into()),
            ..CardQuery::default()
        })
        .unwrap()
        .items;
    assert_eq!(cards.len(), 1);
    engine
        .answer_card(&cards[0].id, &cards[0].binding, "yes", Surface::Web)
        .await
        .unwrap();
}

/// `(workflow, state)` of every run, sorted.
fn states(engine: &Engine) -> Vec<(String, String)> {
    let mut states: Vec<_> = engine
        .runs(&RunQuery::default())
        .unwrap()
        .items
        .into_iter()
        .map(|run| (run.workflow_id, run.state))
        .collect();
    states.sort();
    states
}

fn pairs(expected: [(&str, &str); 3]) -> Vec<(String, String)> {
    expected
        .map(|(workflow, state)| (workflow.to_owned(), state.to_owned()))
        .to_vec()
}

fn run_bin(command: &mut Command) -> String {
    let output = command.env_remove("BOSCO_HOME").output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// A home restored from a backup taken in the middle of three runs the source home finished
/// since: one in the middle of an external call, one admitted and still queued, one waiting for
/// the owner. The outside service received each message once.
struct Copy {
    root: tempfile::TempDir,
    clock: Arc<HandClock>,
    outside: Arc<Outside>,
    /// What `restore` printed under `next:`.
    next: String,
}

const SENT_ONCE: [&str; 3] = ["after the answer", "behind", "slow"];

impl Copy {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let clock = Arc::new(HandClock::new(
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_800_000),
        ));
        let outside = Outside::new();
        let source_home = root.path().join("source");
        let source = open(&source_home, &clock, &outside);
        let note_event = json!({"event": "owner.note@1"});
        let text = "event.payload.text";
        let output = json!({"id": "out", "output": {"sent": "send.ok"}});
        let direct = json!([send_step(text), output]);
        approve(&source, workflow("direct", note_event.clone(), direct)).await;
        let ask = json!([{"id": "sure", "ask": {
            "context": text, "options": ["yes", "no"],
            "on_answer": {
                "yes": [send_step(text), {"id": "said", "output": {"sent": "send.ok"}}],
                "no": [{"id": "kept", "output": {"sent": "False"}}]
            },
            "on_refused": [{"id": "refused", "output": {"sent": "False"}}]
        }}]);
        approve(&source, workflow("asked", note_event, ask)).await;
        let verifier = "a".repeat(64);
        source
            .provision_webhook("signal", &verifier, false)
            .await
            .unwrap();
        let signal = json!({"event": "webhook.wake@1", "source": "webhook", "generation": 1});
        let steps = json!([send_step("'behind'"), output]);
        approve(&source, workflow("signal", signal, steps)).await;

        assert_eq!(note(&source, "asked", "after the answer").await, "waiting");
        let slow = tokio::spawn({
            let source = source.clone();
            async move { note(&source, "direct", "slow").await }
        });
        eventually::eventually(
            Duration::from_secs(10),
            "the outside effect to reach its actuator",
            || async { !outside.received().is_empty() },
        )
        .await;
        let event = json!({"id": "e-1", "kind": "webhook.wake@1",
            "occurred": "2026-12-12T22:00:00+01:00", "payload": {}});
        let admitted = source
            .admit_webhook(&verifier, event.to_string().as_bytes())
            .await
            .unwrap();
        assert!(matches!(admitted, WebhookEvent::Admitted { .. }));
        let unfinished = pairs([
            ("asked", "waiting"),
            ("direct", "running"),
            ("signal", "queued"),
        ]);
        assert_eq!(states(&source), unfinished);

        let backup = root.path().join("backup");
        run_bin(
            Command::new(BIN)
                .arg("--home")
                .arg(&source_home)
                .arg("backup")
                .arg(&backup),
        );
        outside.gate.add_permits(1);
        slow.await.unwrap();
        source.drain_runs().await.unwrap();
        answer(&source).await;
        source.drain_runs().await.unwrap();
        assert_eq!(
            states(&source),
            pairs([
                ("asked", "succeeded"),
                ("direct", "succeeded"),
                ("signal", "succeeded")
            ])
        );
        assert_eq!(outside.received(), SENT_ONCE);
        source.close();
        clock.advance(Duration::from_secs(120));
        let next = restore(root.path());
        Self {
            root,
            clock,
            outside,
            next,
        }
    }

    fn home(&self) -> PathBuf {
        self.root.path().join("restored")
    }

    fn open(&self) -> Engine {
        open(&self.home(), &self.clock, &self.outside)
    }
}

/// Restores `<root>/backup` into `<root>/restored`; what is printed under `next:`.
fn restore(root: &Path) -> String {
    // The command dated the backup by the machine's clock; the homes here live by the tests' one.
    let manifest = root.join("backup/manifest.json");
    let mut value: Value = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    value["created_at"] = json!("2026-12-09T07:00:00Z");
    std::fs::write(&manifest, value.to_string()).unwrap();
    let printed = run_bin(
        Command::new(BIN)
            .arg("restore")
            .arg(root.join("backup"))
            .arg("--home")
            .arg(root.join("restored")),
    );
    printed.split_once("next:").unwrap().1.to_owned()
}

/// What `serve` does with a home before it starts anything.
async fn settle(home: &Path, engine: &Engine) {
    let dirs = AssistantDirs::under(home).unwrap();
    restored::settle(&dirs, engine).await.unwrap();
}

fn tasks(engine: &Engine, category: &str) -> Vec<TaskItem> {
    engine
        .tasks(&TaskQuery {
            category: Some(category.into()),
            ..TaskQuery::default()
        })
        .unwrap()
        .items
}

/// The one summary incident and its text.
fn summary(engine: &Engine) -> (TaskItem, String) {
    let mut found = tasks(engine, "home_restored");
    assert_eq!(found.len(), 1, "one summary");
    let item = found.remove(0);
    let text = engine.task(&item.id).unwrap().unwrap().item.description;
    (item, text)
}

const STOPPED: [(&str, &str); 3] = [
    ("asked", "stopped"),
    ("direct", "stopped"),
    ("signal", "stopped"),
];

// Given a restored home holding a run in the middle of an external call, a queued one and one
//   waiting for the owner, all three finished since by the source home
// When it starts for the first time, then again
// Then the three are stopped with the restore as their cause, before any worker; the question is
//   withdrawn; the call in doubt has its own incident; one summary for the owner names the three
//   and says nothing was sent again; the outside service receives nothing more; the workflows
//   stay in service and a new event runs one normally
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restored_home_stops_its_unfinished_runs_and_sends_nothing_again() {
    let copy = Copy::new().await;
    assert!(
        copy.next.contains("3 unfinished workflow run(s)")
            && copy.next.contains("sends nothing again"),
        "{}",
        copy.next
    );
    let mark = copy.home().join("data/restored.mark");
    assert!(mark.exists());
    let engine = copy.open();
    settle(&copy.home(), &engine).await;
    assert!(!mark.exists());
    assert_eq!(states(&engine), pairs(STOPPED));
    for run in engine.runs(&RunQuery::default()).unwrap().items {
        assert_eq!(run.failure_cause.as_deref(), Some("home_restored"));
        assert!(run.finished_at.is_some());
    }
    let pending = CardQuery {
        state: Some("pending".into()),
        ..CardQuery::default()
    };
    assert!(engine.cards(&pending).unwrap().items.is_empty());
    assert_eq!(tasks(&engine, "effect_recovery").len(), 1);
    let (incident, text) = summary(&engine);
    assert_eq!(incident.kind, "incident");
    assert_eq!(incident.assignee.kind, "owner");
    assert!(
        incident.title.contains("3 exécutions arrêtées"),
        "{}",
        incident.title
    );
    for said in [
        "asked",
        "direct",
        "signal",
        "Rien n’a été renvoyé",
        "à son prochain événement ou à son prochain horaire",
        "Ce qui est urgent est à faire à la main",
    ] {
        assert!(text.contains(said), "{said}: {text}");
    }
    assert!(!text.contains("déclenchez"), "{text}");

    engine.drain_at_startup().await.unwrap();
    engine.drive_webhook().await.unwrap();
    settle(&copy.home(), &engine).await;
    assert_eq!(states(&engine), pairs(STOPPED));
    assert_eq!(copy.outside.received(), SENT_ONCE);
    summary(&engine);

    assert_eq!(note(&engine, "direct", "new").await, "succeeded");
    assert_eq!(
        copy.outside.received(),
        ["after the answer", "behind", "new", "slow"]
    );
    engine.close();
}

// Given a restored home whose first start fails in the middle of its writes, or is cut off after
//   them and before the mark is removed
// When it starts again
// Then the first case has written nothing and the next start does everything; in the second,
//   nothing changes, neither the runs started since nor the one summary
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_first_start_cut_off_is_taken_up_again() {
    let copy = Copy::new().await;
    let mark = copy.home().join("data/restored.mark");
    let bytes = std::fs::read(&mark).unwrap();
    let db = rusqlite::Connection::open(copy.home().join("data/engine.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER cut BEFORE INSERT ON task WHEN NEW.category='home_restored'
         BEGIN SELECT RAISE(ABORT, 'cut'); END;",
    )
    .unwrap();
    let engine = copy.open();
    let dirs = AssistantDirs::under(&copy.home()).unwrap();
    let error = restored::settle(&dirs, &engine).await.unwrap_err();
    let error = format!("{error:#}");
    for said in [
        mark.to_str().unwrap(),
        "removing it",
        "unfinished runs",
        "may repeat a call",
        "cut",
    ] {
        assert!(error.contains(said), "{said}: {error}");
    }
    assert!(mark.exists());
    let before = pairs([
        ("asked", "waiting"),
        ("direct", "running"),
        ("signal", "queued"),
    ]);
    assert_eq!(states(&engine), before);
    assert!(tasks(&engine, "effect_recovery").is_empty());
    engine.close();
    db.execute_batch("DROP TRIGGER cut;").unwrap();
    drop(db);

    let engine = copy.open();
    settle(&copy.home(), &engine).await;
    assert_eq!(states(&engine), pairs(STOPPED));
    assert_eq!(note(&engine, "asked", "later").await, "waiting");
    engine.close();
    std::fs::write(&mark, bytes).unwrap();
    copy.clock.advance(Duration::from_secs(3600));
    let engine = copy.open();
    settle(&copy.home(), &engine).await;
    assert!(!mark.exists());
    let waiting = states(&engine)
        .iter()
        .filter(|(_, state)| state == "waiting")
        .count();
    assert_eq!(waiting, 1, "a run started since is not touched");
    summary(&engine);
    assert_eq!(copy.outside.received(), SENT_ONCE);
    engine.close();
}

/// A home at 09:00 UTC on 2026-12-09, set up by the caller, then backed up and restored.
struct Quiet {
    root: tempfile::TempDir,
    clock: Arc<HandClock>,
    outside: Arc<Outside>,
}

impl Quiet {
    fn new() -> (Self, Engine) {
        let this = Self {
            root: tempfile::tempdir().unwrap(),
            clock: Arc::new(HandClock::new(at("2026-12-09T09:00:00Z"))),
            outside: Outside::new(),
        };
        let source = open(&this.root.path().join("source"), &this.clock, &this.outside);
        (this, source)
    }

    /// Backs the source up, restores it and opens the copy at `now`, settled.
    async fn restored(&self, source: Engine, now: &str) -> Engine {
        run_bin(
            Command::new(BIN)
                .arg("--home")
                .arg(self.root.path().join("source"))
                .arg("backup")
                .arg(self.root.path().join("backup")),
        );
        source.close();
        restore(self.root.path());
        self.clock.set(at(now));
        let engine = open(&self.home(), &self.clock, &self.outside);
        settle(&self.home(), &engine).await;
        engine
    }

    fn home(&self) -> PathBuf {
        self.root.path().join("restored")
    }
}

fn at(utc: &str) -> SystemTime {
    time::OffsetDateTime::parse(utc, &time::format_description::well_known::Rfc3339)
        .unwrap()
        .into()
}

// Given workflows on a schedule, one per catch-up policy, one paused by nobody but due once at
//   10:00 and one due once the next day, backed up at 09:00
// When the copy first starts at 12:30
// Then no missed occurrence runs, whatever its policy; the 13:00 ones run, and so does the
//   instant of the next day; the summary names the schedules that missed something
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn occurrences_missed_since_the_backup_are_skipped_and_the_next_ones_run() {
    let (home, source) = Quiet::new();
    let step =
        |message: &str| json!([send_step(message), {"id": "out", "output": {"sent": "send.ok"}}]);
    for policy in ["once", "all", "skip"] {
        let hourly = json!({"event": "clock.cron@1", "expression": "0 * * * *",
            "timezone": "UTC", "catch_up": policy});
        let message = format!("'{policy}'");
        approve(&source, workflow(policy, hourly, step(&message))).await;
    }
    for (id, instant) in [
        ("passed", "2026-12-09T10:00:00Z"),
        ("tomorrow", "2026-12-10T10:00:00Z"),
    ] {
        let once = json!({"event": "clock.once@1", "at": instant});
        let message = format!("'{id}'");
        approve(&source, workflow(id, once, step(&message))).await;
    }
    let copy = home.restored(source, "2026-12-09T12:30:00Z").await;
    copy.wake_due_crons().await.unwrap();
    copy.wake_due_clocks().await.unwrap();
    assert!(home.outside.received().is_empty());
    let (_, text) = summary(&copy);
    for missed in ["once", "all", "skip", "passed"] {
        assert!(text.contains(missed), "{missed}: {text}");
    }
    assert!(!text.contains("tomorrow"), "{text}");
    home.clock.set(at("2026-12-09T13:00:00Z"));
    copy.wake_due_crons().await.unwrap();
    assert_eq!(home.outside.received(), ["all", "once", "skip"]);
    home.clock.set(at("2026-12-10T10:00:00Z"));
    copy.wake_due_clocks().await.unwrap();
    assert!(home.outside.received().contains(&"tomorrow".to_owned()));
    copy.close();
}

// Given a one-time mission and a recurring one, both due after the backup, and one due later
// When the copy first starts past their time
// Then none fires; the one-time one is stopped and named, the recurring one keeps its rhythm and
//   the later one is untouched; a reminder due meanwhile still leaves its notice
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missions_due_since_the_backup_do_not_fire_and_reminders_do() {
    let (home, source) = Quiet::new();
    for (title, delay, every) in [
        ("Appeler", Some(60), None),
        ("Relever", Some(60), Some(120)),
        ("Plus tard", Some(600), None),
    ] {
        source
            .create_mission(NewMission {
                persona: "budget".into(),
                title: Some(title.into()),
                goal: "Faire".into(),
                in_minutes: delay,
                at: None,
                every_minutes: every,
            })
            .await
            .unwrap();
    }
    let reminder = NewTimer {
        label: "Rappel".into(),
        in_minutes: Some(30),
        ..NewTimer::default()
    };
    source
        .create_timer(TimerCreator::Owner, reminder)
        .await
        .unwrap();
    let copy = home.restored(source, "2026-12-09T12:30:00Z").await;
    let lease = Duration::from_secs(60);
    assert!(copy.claim_due_mission(lease).await.unwrap().is_none());
    let state = |title: &str| {
        let missions = copy.missions(false).unwrap();
        let mission = missions.into_iter().find(|m| m.title == title).unwrap();
        (mission.state, mission.next_due_at)
    };
    assert_eq!(state("Appeler"), ("stopped".into(), None));
    let next = |utc: &str| ("active".to_owned(), Some(utc.to_owned()));
    assert_eq!(state("Relever"), next("2026-12-09T14:00:00Z"));
    assert_eq!(state("Plus tard"), next("2026-12-09T19:00:00Z"));
    let (_, text) = summary(&copy);
    assert!(
        text.contains("Appeler") && text.contains("Relever"),
        "{text}"
    );
    assert!(!text.contains("Plus tard"), "{text}");
    assert_eq!(copy.fire_due_timers().await.unwrap(), 1);
    home.clock.set(at("2026-12-09T14:00:00Z"));
    let claimed = copy.claim_due_mission(lease).await.unwrap().unwrap();
    assert_eq!(claimed.mission.title, "Relever");
    copy.close();
}

// Given tasks to do: for a persona that starts its tasks by itself (one held behind another),
//   for one that does not and for the owner, and one a persona was working on
// When the copy starts and its automatic loop looks
// Then none starts; those the loop would have taken are blocked with their reason and named in
//   the summary, the others are untouched, the interrupted one is failed and not run again;
//   once the owner puts one back to do, the loop takes it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automatic_tasks_of_a_restored_home_wait_for_the_owner() {
    let (home, source) = Quiet::new();
    source.set_personas(["budget", "ops"]);
    let personas = home.root.path().join("source/config/personas");
    for (id, auto) in [("budget", "true"), ("ops", "false")] {
        std::fs::write(
            personas.join(format!("{id}.md")),
            format!(
                "---\ndescription: \"{id}\"\naccess: full\ntools: {{}}\nmemory: false\nauto_tasks: {auto}\n---\nTravaille.\n"
            ),
        )
        .unwrap();
    }
    let create = async |title: &str, assignee: &str| {
        let task = NewTask {
            title: title.into(),
            description: "Écrire au client".into(),
            category: "divers".into(),
            due_at: None,
            assignee: assignee.into(),
            result_request: false,
        };
        source
            .create_owner_task(task, home.clock.now())
            .await
            .unwrap()
            .item
    };
    let running = create("En cours", "persona:budget").await;
    let everyone = ["budget".to_owned()];
    let lease = Duration::from_secs(600);
    let claim = async |engine: &Engine, attempt: &str| {
        engine
            .claim_auto_task(&everyone, 5, 5, 50, attempt, lease)
            .await
            .unwrap()
            .map(|(_, started)| started.task.item.title)
    };
    assert_eq!(claim(&source, "a").await.as_deref(), Some("En cours"));
    let first = create("Première", "persona:budget").await;
    let second = create("Seconde", "persona:budget").await;
    let after = TaskEdit {
        after: Some(vec![first.id.clone()]),
        ..TaskEdit::default()
    };
    source
        .edit_task_as_owner(&second.id, second.revision, after, home.clock.now())
        .await
        .unwrap();
    let manual = create("À la main", "persona:ops").await;
    let mine = create("À moi", "owner").await;

    let copy = home.restored(source, "2026-12-09T09:05:00Z").await;
    copy.set_personas(["budget", "ops"]);
    copy.fail_interrupted_delegations().await.unwrap();
    assert_eq!(claim(&copy, "b").await, None);
    let read = |id: &str| copy.task(id).unwrap().unwrap();
    for id in [&first.id, &second.id] {
        let task = read(id);
        assert_eq!(task.item.state, "blocked");
        let reason = task.block_reason.unwrap();
        assert!(reason.contains("restauré"), "{reason}");
    }
    assert_eq!(read(&manual.id).item.state, "todo");
    assert_eq!(read(&mine.id).item.state, "todo");
    assert_eq!(read(&running.id).item.state, "failure");
    let (_, text) = summary(&copy);
    assert!(
        text.contains("Première") && text.contains("Seconde"),
        "{text}"
    );
    assert!(!text.contains("À la main"), "{text}");

    let back = TaskEdit {
        state: Some("todo".into()),
        ..TaskEdit::default()
    };
    let revision = read(&first.id).item.revision;
    let edited = copy
        .edit_task_as_owner(&first.id, revision, back, home.clock.now())
        .await
        .unwrap();
    assert!(matches!(edited, Edit::Edited(_)), "{edited:?}");
    assert_eq!(claim(&copy, "c").await.as_deref(), Some("Première"));
    copy.close();
}

// Given many unfinished runs in the backup
// When the copy starts
// Then the summary gives their number and names the first ones only
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_summary_is_bounded() {
    let (home, source) = Quiet::new();
    let ask = json!([{"id": "sure", "ask": {"context": "event.payload.text", "options": ["yes"],
        "on_answer": {"yes": [{"id": "said", "output": {"sent": "True"}}]},
        "on_refused": [{"id": "refused", "output": {"sent": "False"}}]}}]);
    approve(
        &source,
        workflow("asked", json!({"event": "owner.note@1"}), ask),
    )
    .await;
    for n in 0..25 {
        assert_eq!(note(&source, "asked", &format!("n{n}")).await, "waiting");
    }
    let copy = home.restored(source, "2026-12-09T09:05:00Z").await;
    let (item, text) = summary(&copy);
    assert!(item.title.contains("25 exécutions"), "{}", item.title);
    assert_eq!(text.matches("- asked").count(), 10, "{text}");
    assert!(text.contains("et 15 autres"), "{text}");
    copy.close();
}

// Given a restored home whose Telegram channel knew a position, had asked a question and serves a
//   morning summary at 08:00, and the owner's messages still waiting at the Bot API, one of them
//   already answered by the source home
// When it first starts at 10:00 in Paris and its channel polls
// Then no waiting message is answered, no question is asked again, the day's summary is not sent
//   again and the next day's is, and the restore is told once, in one line
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_telegram_channel_of_a_restored_home_replays_nothing() {
    let copy = Copy::new().await;
    let dirs = AssistantDirs::under(&copy.home()).unwrap();
    dirs.create().unwrap();
    std::fs::write(
        dirs.config_dir.join("telegram.json"),
        json!({"owner_user_id": 7, "chat_id": 7, "notify": {"enabled": true}, "digest_at": "08:00",
            "quiet_start": "03:00", "quiet_end": "03:01"})
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        dirs.models_path(),
        json!({
            "providers": {"mock": {"base_url": "http://127.0.0.1:9/v1",
                "api_key_env": "BOSCO_TEST_KEY_NEVER_SET", "headers": {},
                "connect_timeout_ms": 2000, "request_timeout_ms": 20000}},
            "models": {"mock/mock-model": {"provider": "mock", "model": "mock-model",
                "reasoning_history": "preserve", "context_window": 128000, "supports_tools": true}}
        })
        .to_string(),
    )
    .unwrap();
    let state = dirs.data_dir.join("telegram-state.json");
    std::fs::write(
        &state,
        r#"{"offset": 50, "bot": "1", "notified": [], "last_digest_day": "2026-12-08", "last_digest_at": 1}"#,
    )
    .unwrap();
    // 2026-12-09T09:00:00Z, 10:00 in Paris.
    copy.clock.set(at("2026-12-09T09:00:00Z"));
    let engine = copy.open();
    settle(&copy.home(), &engine).await;

    let server = MockServer::start().await;
    let sent = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    Mock::given(method("POST"))
        .respond_with(move |request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
            let offset = body["offset"].as_i64().unwrap_or(0);
            let message = |id: i64| {
                json!({"update_id": id, "message": {"message_id": id, "date": sent, "text": "Écris au client",
                    "from": {"id": 7, "is_bot": false, "first_name": "x"},
                    "chat": {"id": 7, "type": "private"}}})
            };
            let result = if request.url.path().ends_with("/getUpdates") {
                [60, 61].into_iter().filter(|id| offset < 0 || *id >= offset).map(message).collect()
            } else {
                json!({})
            };
            ResponseTemplate::new(200).set_body_json(json!({"ok": true, "result": result}))
        })
        .mount(&server)
        .await;
    let personas = PersonaHost::start(&dirs, None, &engine, Presence::Owner).unwrap();
    let channel = |now: &str| {
        let now = at(now);
        personas
            .telegram_at(Some("1:fake".into()), &server.uri(), Duration::ZERO)
            .unwrap()
            .unwrap()
            .with_engine(engine.clone())
            .with_clock(Arc::new(move || now))
    };
    let today = channel("2026-12-09T09:00:00Z");
    for _ in 0..3 {
        assert_eq!(today.poll_once().await.unwrap(), 0, "no waiting message");
    }
    let texts = async || -> Vec<String> {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path().ends_with("/sendMessage"))
            .map(|request| {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                body["text"].as_str().unwrap().to_owned()
            })
            .collect()
    };
    let told = texts().await;
    let restored: Vec<_> = told
        .iter()
        .filter(|text| text.contains("restauré"))
        .collect();
    assert_eq!(restored.len(), 1, "{told:?}");
    assert!(restored[0].contains("3 exécutions arrêtées"), "{told:?}");
    assert_eq!(told.len(), 1, "no question, no summary: {told:?}");
    let tomorrow = channel("2026-12-10T07:30:00Z");
    tomorrow.poll_once().await.unwrap();
    assert_eq!(texts().await.len(), 2, "the next summary goes");
    drop((today, tomorrow));
    personas.close().await;
    engine.close();
}

// Given a restored home with unfinished runs
// When the real server starts on it
// Then its runs were stopped by the restore before any worker saw them, and the mark is gone
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_server_settles_a_restored_home_before_its_workers() {
    use std::io::BufRead;
    let copy = Copy::new().await;
    let mut server = Command::new(BIN)
        .arg("--home")
        .arg(copy.home())
        .args(["serve", "--listen", "127.0.0.1:0"])
        .env("BOSCO_TOKEN", "0123456789abcdef0123456789abcdef")
        .env("XDG_CONFIG_HOME", copy.root.path().join("xdg"))
        .env_remove("BOSCO_HOME")
        .env_remove("BOSCO_TELEGRAM_BOT_TOKEN")
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = server.stderr.take().unwrap();
    let (sender, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(stderr)
            .lines()
            .map_while(Result::ok)
        {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let mut said = Vec::new();
    let mut listening = false;
    while let Ok(line) = received.recv_timeout(Duration::from_secs(30)) {
        let reached = line.contains("listening on");
        said.push(line);
        if reached {
            listening = true;
            break;
        }
    }
    assert!(listening, "the server did not listen: {said:?}");
    server.kill().unwrap();
    server.wait().unwrap();
    assert!(
        said.iter()
            .any(|line| line.contains("restored home: stopped 3")),
        "{said:?}"
    );
    assert!(!copy.home().join("data/restored.mark").exists());
    let engine = copy.open();
    assert_eq!(states(&engine), pairs(STOPPED));
    engine.close();
}

// Given a home restored and never started
// When it is backed up and that backup restored
// Then the second copy has a mark of its own
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_mark_is_not_carried_by_a_backup() {
    let copy = Copy::new().await;
    let second = copy.root.path().join("second");
    let run = |command: &mut Command| run_bin(command);
    run(Command::new(BIN)
        .arg("--home")
        .arg(copy.home())
        .arg("backup")
        .arg(&second));
    assert!(!second.join("data/restored.mark").exists());
    let home = copy.root.path().join("again");
    run(Command::new(BIN)
        .arg("restore")
        .arg(&second)
        .arg("--home")
        .arg(&home));
    let mark = |home: &Path| std::fs::read(home.join("data/restored.mark")).unwrap();
    assert_ne!(mark(&home), mark(&copy.home()));
}

// Given a restored home first served by an older release, which does not read the mark: its
//   queued run went on and a new one waits for the owner
// When this release starts on it weeks later
// Then nothing is stopped, skipped or blocked, the Telegram position is kept, the mark is gone
//   and one incident says that nothing was stopped; the next start says nothing more
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restored_home_already_in_use_is_left_alone() {
    let copy = Copy::new().await;
    let mark = copy.home().join("data/restored.mark");
    let state = copy.home().join("data/telegram-state.json");
    std::fs::write(&state, r#"{"offset": 50}"#).unwrap();
    let engine = copy.open();
    engine.drain_at_startup().await.unwrap();
    engine.drive_webhook().await.unwrap();
    assert_eq!(note(&engine, "asked", "weeks").await, "waiting");
    let before = states(&engine);
    copy.clock.advance(Duration::from_secs(20 * 24 * 3600));
    for _ in 0..2 {
        settle(&copy.home(), &engine).await;
        assert!(!mark.exists());
        assert_eq!(states(&engine), before);
        assert_eq!(
            std::fs::read_to_string(&state).unwrap(),
            r#"{"offset": 50}"#
        );
        let (incident, text) = summary(&engine);
        assert!(
            incident.title.contains("rien n’a été arrêté"),
            "{}",
            incident.title
        );
        assert!(text.contains("déjà servi"), "{text}");
    }
    engine.close();
}

// Given a backup made by an older release of a home whose mark was never removed
// When it is restored
// Then the copy has its own mark, not that one, and settles as any restored home
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mark_found_in_a_backup_is_not_restored() {
    use sha2::Digest;
    let copy = Copy::new().await;
    let backup = copy.root.path().join("backup");
    std::fs::write(backup.join("data/restored.mark"), "old").unwrap();
    let manifest = backup.join("manifest.json");
    let mut value: Value = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    value["files"].as_array_mut().unwrap().push(json!({
        "path": "data/restored.mark", "size": 3, "sha256": hex::encode(sha2::Sha256::digest(b"old"))
    }));
    std::fs::write(&manifest, value.to_string()).unwrap();
    std::fs::remove_dir_all(copy.home()).unwrap();
    restore(copy.root.path());
    let mark = std::fs::read_to_string(copy.home().join("data/restored.mark")).unwrap();
    assert_ne!(mark, "old");
    let engine = copy.open();
    // What the owner may do offline between the restore and the first start is not a use.
    engine
        .provision_webhook("fresh", &"b".repeat(64), true)
        .await
        .unwrap();
    settle(&copy.home(), &engine).await;
    assert_eq!(states(&engine), pairs(STOPPED));
    engine.close();
}

// Given a schedule due at 10:00 and 11:00, a backup made at 07:00, and a machine whose clock says
//   it is the day before
// When the copy first starts, then again once the clock is right, at 12:30
// Then the first start is refused, saying both dates and what to do, with nothing changed; the
//   second one skips what was missed
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clock_behind_the_backup_refuses_the_first_start() {
    let (home, source) = Quiet::new();
    let hourly = json!({"event": "clock.cron@1", "expression": "0 * * * *", "timezone": "UTC",
        "catch_up": "once"});
    let steps = json!([send_step("'hourly'"), {"id": "out", "output": {"sent": "send.ok"}}]);
    approve(&source, workflow("hourly", hourly, steps)).await;
    run_bin(
        Command::new(BIN)
            .arg("--home")
            .arg(home.root.path().join("source"))
            .arg("backup")
            .arg(home.root.path().join("backup")),
    );
    source.close();
    restore(home.root.path());
    home.clock.set(at("2026-12-08T12:00:00Z"));
    let copy = open(&home.home(), &home.clock, &home.outside);
    let dirs = AssistantDirs::under(&home.home()).unwrap();
    let error = restored::settle(&dirs, &copy).await.unwrap_err();
    let error = format!("{error:#}");
    for said in [
        "2026-12-08T12:00:00Z",
        "2026-12-09T07:00:00Z",
        "set the clock",
        "start again",
    ] {
        assert!(error.contains(said), "{said}: {error}");
    }
    assert!(home.home().join("data/restored.mark").exists());
    assert!(tasks(&copy, "home_restored").is_empty());
    home.clock.set(at("2026-12-09T12:30:00Z"));
    settle(&home.home(), &copy).await;
    copy.wake_due_crons().await.unwrap();
    assert!(home.outside.received().is_empty());
    home.clock.set(at("2026-12-09T13:00:00Z"));
    copy.wake_due_crons().await.unwrap();
    assert_eq!(home.outside.received(), ["hourly"]);
    copy.close();
}
