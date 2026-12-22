//! The nightly backups: when one is due on the owner's clock, what is kept and deleted, what a
//! failure leaves, and what the page, health and Telegram say. The clock is moved by hand.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use assistant::AssistantDirs;
use assistant::grants::Presence;
use assistant::pairing::PairingStore;
use assistant::persona_host::PersonaHost;
use assistant::web::{HostConfig, HostState, router};
use assistant_engine::Engine;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

#[path = "support/clock.rs"]
mod clock;
use clock::HandClock;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const ORIGIN: &str = "http://127.0.0.1:8711";
const PATH: &str = "/api/v1/admin/backups";
const HOUR: Duration = Duration::from_secs(3600);
const DAY: Duration = Duration::from_secs(24 * 3600);

fn at(utc: &str) -> SystemTime {
    time::OffsetDateTime::parse(utc, &time::format_description::well_known::Rfc3339)
        .unwrap()
        .into()
}

struct Home {
    root: tempfile::TempDir,
    clock: Arc<HandClock>,
    engine: Engine,
    state: HostState,
    app: axum::Router,
    cookie: String,
}

impl Home {
    async fn new(now: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(root.path()).unwrap();
        dirs.create().unwrap();
        std::fs::write(dirs.config_dir.join("config.json"), "{}").unwrap();
        Self::start(root, now).await
    }

    async fn start(root: tempfile::TempDir, now: &str) -> Self {
        let dirs = AssistantDirs::under(root.path()).unwrap();
        let clock = Arc::new(HandClock::new(at(now)));
        let engine = Engine::open_with_clock(dirs.engine_db(), clock.clone()).unwrap();
        let config = HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: None,
        };
        let state = HostState::new(engine.clone(), dirs.browser_db(), TOKEN.into(), &config)
            .unwrap()
            .with_assistant_dirs(&dirs);
        let app = router(state.clone());
        let code = PairingStore::open(&dirs.browser_db())
            .unwrap()
            .mint_code(time::OffsetDateTime::now_utc().unix_timestamp() * 1000)
            .unwrap();
        let paired = app
            .clone()
            .oneshot(
                Request::post("/api/v1/pair/exchange")
                    .header(header::ORIGIN, ORIGIN)
                    .body(Body::from(json!({"code": code}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let cookie = paired.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split_once("; ")
            .unwrap()
            .0
            .to_owned();
        Self {
            root,
            clock,
            engine,
            state,
            app,
            cookie,
        }
    }

    /// Stops this host and starts another one on the same home.
    async fn restart(self, now: &str) -> Self {
        let Self {
            root,
            engine,
            state,
            app,
            ..
        } = self;
        drop(app);
        drop(state);
        engine.close();
        Self::start(root, now).await
    }

    fn backups(&self) -> PathBuf {
        self.root.path().join("backups")
    }

    /// One look of the host's loop at `now`.
    async fn look(&self, now: &str) {
        self.clock.set(at(now));
        self.state.look_at_automatic_backups().await;
    }

    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> Response {
        self.app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header("cookie", &self.cookie)
                    .header("origin", ORIGIN)
                    .header("x-assistant-request", "1")
                    .header("content-type", "application/json")
                    .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    async fn listed(&self) -> Value {
        body(self.send("GET", PATH, None).await).await
    }

    /// The automatic part of the page.
    async fn automatic(&self) -> Value {
        self.listed().await["automatic"].clone()
    }

    async fn save(&self, enabled: bool, at: &str, keep: u64) -> Response {
        let revision = self.automatic().await["revision"].clone();
        let write = json!({"revision": revision, "enabled": enabled, "at": at, "keep": keep});
        self.send("PUT", PATH, Some(write)).await
    }

    /// The names of the automatic backups in the folder, oldest first.
    fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(self.backups())
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.starts_with("backup-auto-2"))
            .collect();
        names.sort();
        names
    }

    fn assistant_json(&self) -> Option<Value> {
        let text = std::fs::read(self.root.path().join("config/assistant.json")).ok()?;
        Some(serde_json::from_slice(&text).unwrap())
    }

    /// Makes every copy fail half way, after the configuration, until the file is removed.
    #[cfg(unix)]
    fn break_copy(&self) -> PathBuf {
        use std::os::unix::ffi::OsStrExt;
        let file = self
            .root
            .path()
            .join("data")
            .join(std::ffi::OsStr::from_bytes(b"zz-\xff"));
        std::fs::write(&file, "x").unwrap();
        file
    }
}

async fn body(response: Response) -> Value {
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

// Given an existing home where nothing was ever set, and in its backup folder a backup made from
//   the page, a folder and a file of the owner, and a link and a folder named like automatic ones
// When nine nights pass at 03:00 in Paris, looked at several times a night
// Then each night gives one backup, listed as automatic and restorable; the seven most recent are
//   kept; everything the host did not write at night is still there
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_backup_a_night_is_written_by_default_and_seven_are_kept() {
    let home = Home::new("2026-12-01T01:59:00Z").await;
    let made = body(home.send("POST", PATH, None).await).await;
    assert_eq!(made["automatic"], false);
    let by_hand = made["name"].as_str().unwrap().to_owned();
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::write(elsewhere.path().join("kept"), "x").unwrap();
    let link = home.backups().join("backup-auto-20200101-030000-AAAAAA");
    std::os::unix::fs::symlink(elsewhere.path(), &link).unwrap();
    // The owner's own folders: a plain one, one with a nearby name, one copied from a backup.
    std::fs::create_dir(home.backups().join("photos")).unwrap();
    std::fs::create_dir(home.backups().join("backup-auto-mine")).unwrap();
    let copied = home.backups().join("backup-auto-20200102-030000-BBBBBB");
    std::fs::create_dir(&copied).unwrap();
    std::fs::copy(
        home.backups().join(&by_hand).join("manifest.json"),
        copied.join("manifest.json"),
    )
    .unwrap();
    std::fs::write(home.backups().join("notes.txt"), "x").unwrap();
    let foreign = |names: Vec<String>| -> Vec<String> {
        names
            .into_iter()
            .filter(|name| !name.starts_with("backup-auto-2020"))
            .collect()
    };

    home.look("2026-12-01T01:59:30Z").await;
    assert!(foreign(home.names()).is_empty(), "02:59 in Paris");
    for day in 1..=9 {
        for minute in ["00", "01", "30"] {
            home.look(&format!("2026-12-{day:02}T02:{minute}:00Z"))
                .await;
        }
        home.look(&format!("2026-12-{day:02}T20:00:00Z")).await;
        assert_eq!(foreign(home.names()).len(), day.min(7), "night {day}");
    }
    let names = foreign(home.names());
    assert!(names[0].starts_with("backup-auto-20261203-"), "{names:?}");
    assert!(names[6].starts_with("backup-auto-20261209-"), "{names:?}");
    for kept in [
        by_hand.as_str(),
        "photos",
        "backup-auto-mine",
        "backup-auto-20200102-030000-BBBBBB",
        "notes.txt",
    ] {
        assert!(home.backups().join(kept).exists(), "{kept}");
    }
    assert!(link.is_symlink() && elsewhere.path().join("kept").exists());

    let listed = home.listed().await;
    let entry = |name: &str| {
        listed["backups"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap()
            .clone()
    };
    assert_eq!(entry(&names[6])["automatic"], true);
    assert_eq!(entry(&names[6])["complete"], true);
    assert_eq!(entry(&by_hand)["automatic"], false);
    let automatic = &listed["automatic"];
    assert_eq!(automatic["enabled"], true);
    assert_eq!(automatic["at"], "03:00");
    assert_eq!(automatic["keep"], 7);
    assert_eq!(automatic["running"], false);
    assert_eq!(automatic["last_success"], "2026-12-09T02:00:00Z");
    assert_eq!(automatic["last_failure"], Value::Null);
    assert_eq!(automatic["next"], "2026-12-10T02:00:00Z");
    assert_eq!(
        home.assistant_json(),
        None,
        "no key an older release refuses"
    );
    let restored = elsewhere.path().join("home");
    assistant::restore::restore(&home.backups().join(&names[6]), &restored).unwrap();
}

// Given a host that was off at 03:00
// When it starts at 10:00, then is stopped and started again the same day
// Then the missed backup is made at the first look and not made again that day
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_night_missed_while_off_is_made_after_the_next_start_once() {
    let home = Home::new("2026-12-01T02:00:00Z").await;
    home.look("2026-12-01T02:00:00Z").await;
    let home = home.restart("2026-12-04T09:00:00Z").await;
    home.look("2026-12-04T09:01:00Z").await;
    assert_eq!(home.names().len(), 2);
    let home = home.restart("2026-12-04T15:00:00Z").await;
    home.look("2026-12-04T15:01:00Z").await;
    assert_eq!(home.names().len(), 2);
    assert_eq!(home.automatic().await["next"], "2026-12-05T02:00:00Z");
}

// Given an hour of 23:30 and a host on from 09:00 to 22:00 only
// When seven days pass
// Then each day after the first gives one backup, a minute after the start, and only one
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_hour_the_host_is_never_on_still_gives_a_backup_a_day() {
    let mut home = Home::new("2026-12-01T08:00:00Z").await;
    home.save(true, "23:30", 30).await;
    for day in 1..=7 {
        if day > 1 {
            home = home.restart(&format!("2026-12-{day:02}T08:00:00Z")).await;
        }
        for time in ["08:01", "08:02", "14:00", "20:59"] {
            home.look(&format!("2026-12-{day:02}T{time}:00Z")).await;
            assert_eq!(home.names().len(), day - 1, "day {day} at {time}");
        }
    }
}

// Given a host off at 23:30 one evening, on all the time afterwards
// When it makes up for it at 09:00 and the next days pass, looked at every half hour
// Then no date has two; the evening of that day is passed over once, and every following date has
//   its backup at 23:30 again, not at midnight
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_backup_made_up_for_does_not_move_the_following_ones() {
    let home = Home::new("2026-12-01T12:00:00Z").await;
    home.save(true, "23:30", 30).await;
    home.look("2026-12-01T12:00:00Z").await;
    let home = home.restart("2026-12-02T08:00:00Z").await;
    home.look("2026-12-02T08:01:00Z").await;
    assert_eq!(home.names().len(), 1);
    assert_eq!(home.automatic().await["next"], "2026-12-03T22:30:00Z");
    for day in 2..=5 {
        for half in 17..48 {
            let (hour, minute) = (half / 2, if half % 2 == 0 { "00" } else { "30" });
            home.look(&format!("2026-12-{day:02}T{hour:02}:{minute}:00Z"))
                .await;
        }
        for hour in 0..8 {
            home.look(&format!("2026-12-{:02}T{hour:02}:00:00Z", day + 1))
                .await;
        }
    }
    let stamps: Vec<String> = home
        .names()
        .iter()
        .map(|name| name["backup-auto-".len()..][..13].to_owned())
        .collect();
    assert_eq!(
        stamps,
        [
            "20261202-0801",
            "20261203-2230",
            "20261204-2230",
            "20261205-2230"
        ]
    );
}

// Given a cause that makes every attempt fail
// When a day passes, looked at every half hour
// Then attempts are made at the hour, one hour later, then every six hours, and at the next
//   night's hour whatever the last wait
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_failures_are_retried_less_often() {
    let home = Home::new("2026-12-01T02:00:00Z").await;
    home.break_copy();
    let mut attempts = Vec::new();
    for half in 4..=52 {
        let (day, half) = (1 + half / 48, half % 48);
        let now = format!(
            "2026-12-{day:02}T{:02}:{}:00Z",
            half / 2,
            if half % 2 == 0 { "00" } else { "30" }
        );
        home.look(&now).await;
        if home.automatic().await["last_failure"]["at"] == now.as_str() {
            attempts.push(now[8..13].to_owned());
        }
    }
    assert_eq!(
        attempts,
        ["01T02", "01T03", "01T09", "01T15", "01T21", "02T02"]
    );
}

// Given two good automatic backups with one kept at most, and a file whose copy fails
// When the night comes, then half an hour, an hour and the next hours pass
// Then the failure leaves no partial folder and deletes nothing older, is tried again an hour
//   later and not before, and the page gives its time and reason; once the cause is gone the
//   backup is made, the oldest goes, and the last failure stays readable
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failure_half_way_deletes_nothing_and_is_retried_an_hour_later() {
    let home = Home::new("2026-12-01T02:00:00Z").await;
    home.look("2026-12-01T02:00:00Z").await;
    home.look("2026-12-02T02:00:00Z").await;
    let before = home.names();
    assert_eq!(before.len(), 2);
    assert_eq!(home.save(true, "03:00", 1).await.status(), StatusCode::OK);
    let broken = home.break_copy();
    let folder = |home: &Home| std::fs::read_dir(home.backups()).unwrap().count();
    home.look("2026-12-03T02:00:00Z").await;
    assert_eq!(home.names(), before);
    assert_eq!(folder(&home), 2);
    let automatic = home.automatic().await;
    assert_eq!(automatic["last_failure"]["at"], "2026-12-03T02:00:00Z");
    assert_eq!(automatic["last_failure"]["reason"], "failed");
    let message = automatic["last_failure"]["message"].as_str().unwrap();
    assert!(message.contains("not UTF-8"), "{message}");
    assert_eq!(automatic["last_success"], "2026-12-02T02:00:00Z");
    assert_eq!(automatic["next"], "2026-12-03T03:00:00Z");
    std::fs::remove_file(broken).unwrap();
    home.look("2026-12-03T02:59:00Z").await;
    assert_eq!(home.names(), before, "not before the hour");
    home.look("2026-12-03T03:00:00Z").await;
    let after = home.names();
    assert_eq!(after.len(), 1);
    assert!(!before.contains(&after[0]));
    let automatic = home.automatic().await;
    assert_eq!(automatic["last_success"], "2026-12-03T03:00:00Z");
    assert_eq!(automatic["last_failure"]["at"], "2026-12-03T02:00:00Z");
}

// Given data larger than the free space (a sparse file), then a backup folder that is a link
// When a backup is due
// Then each is a failure with its own reason, and nothing behind the link is written or deleted
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_is_a_failure_with_its_reason() {
    let home = Home::new("2026-12-01T02:00:00Z").await;
    let sparse = home.root.path().join("data/huge.bin");
    std::fs::File::create(&sparse)
        .unwrap()
        .set_len(15 << 40)
        .unwrap();
    home.look("2026-12-01T02:00:00Z").await;
    let failure = home.automatic().await["last_failure"].clone();
    assert_eq!(failure["reason"], "insufficient_space");
    assert!(home.names().is_empty());
    std::fs::remove_file(sparse).unwrap();

    std::fs::remove_dir_all(home.backups()).unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::create_dir(elsewhere.path().join("backup-auto-20200101-030000-AAAAAA")).unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), home.backups()).unwrap();
    home.look("2026-12-02T02:00:00Z").await;
    assert_eq!(std::fs::read_dir(elsewhere.path()).unwrap().count(), 1);
    std::fs::remove_file(home.backups()).unwrap();
    let failure = home.automatic().await["last_failure"].clone();
    assert_eq!(failure["reason"], "backup_location");
    assert_eq!(failure["at"], "2026-12-02T02:00:00Z");
}

// Given a week of backups with three kept
// When the machine's clock jumps a year ahead for a night, then comes back
// Then the wrong date gives one backup, the nights go on at once afterwards, a date already
//   served is not served again, and the most recently written ones are kept whatever their dates
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clock_that_jumps_neither_repeats_nor_silences_the_nights() {
    let home = Home::new("2026-12-01T02:00:00Z").await;
    home.save(true, "03:00", 3).await;
    for day in 1..=3 {
        home.look(&format!("2026-12-{day:02}T02:00:00Z")).await;
    }
    for minute in 0..5 {
        home.look(&format!("2027-12-04T02:0{minute}:00Z")).await;
    }
    assert_eq!(home.names().len(), 3);
    home.look("2026-12-03T12:00:00Z").await;
    home.look("2026-12-02T12:00:00Z").await;
    let kept = home.names();
    assert!(kept[2].starts_with("backup-auto-20271204-"), "{kept:?}");
    for day in 4..=6 {
        home.look(&format!("2026-12-{day:02}T02:00:00Z")).await;
        assert!(
            home.names()
                .iter()
                .any(|name| name.starts_with(&format!("backup-auto-202612{day:02}-"))),
            "night {day}: {:?}",
            home.names()
        );
    }
    let kept = home.names();
    assert_eq!(kept.len(), 3);
    assert!(kept[0].starts_with("backup-auto-20261204-"), "{kept:?}");
    assert!(kept[2].starts_with("backup-auto-20261206-"), "{kept:?}");
    assert_eq!(home.automatic().await["next"], "2026-12-07T02:00:00Z");
}

// Given a failure recorded by a clock a year ahead
// When the clock is put right
// Then the backup due now does not wait for that date
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failure_dated_in_the_future_delays_nothing() {
    let home = Home::new("2027-12-01T02:00:00Z").await;
    let broken = home.break_copy();
    home.look("2027-12-01T02:00:00Z").await;
    std::fs::remove_file(broken).unwrap();
    home.look("2026-12-01T02:00:00Z").await;
    assert_eq!(home.names().len(), 1);
}

// Given an owner who moves west after a backup, then east, and nights when clocks change
// When each date's hour comes in his zone
// Then each local date gives one backup at most, an hour that does not exist gives one when the
//   clocks change, and an hour that exists twice gives one, at its first
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_backup_per_local_date_whatever_the_zone_and_the_season() {
    let home = Home::new("2026-12-01T02:00:00Z").await;
    home.save(true, "03:00", 30).await;
    home.look("2026-12-01T02:00:00Z").await;
    home.look("2026-12-02T02:00:00Z").await;
    assert_eq!(home.names().len(), 2);
    // Honolulu is still on the 1st, already served, then lives the 2nd, served too.
    home.engine
        .set_owner_zone("Pacific/Honolulu")
        .await
        .unwrap();
    home.look("2026-12-02T03:00:00Z").await;
    home.look("2026-12-02T14:00:00Z").await;
    assert_eq!(home.names().len(), 2);
    home.look("2026-12-03T13:00:00Z").await;
    assert_eq!(home.names().len(), 3);
    // Tokyo is on the 3rd, served, until 15:00 UTC; the 4th begins there at 03:00.
    home.engine.set_owner_zone("Asia/Tokyo").await.unwrap();
    home.look("2026-12-03T14:00:00Z").await;
    home.look("2026-12-03T17:59:00Z").await;
    assert_eq!(home.names().len(), 3);
    home.look("2026-12-03T18:00:00Z").await;
    assert_eq!(home.names().len(), 4);

    home.engine.set_owner_zone("Europe/Paris").await.unwrap();
    home.save(true, "02:30", 30).await;
    // 02:30 does not exist on 2027-03-28 in Paris: the clocks change at 01:00 UTC.
    home.look("2027-03-27T12:00:00Z").await;
    assert_eq!(home.names().len(), 5);
    home.look("2027-03-28T00:59:00Z").await;
    assert_eq!(home.names().len(), 5);
    home.look("2027-03-28T01:00:00Z").await;
    assert_eq!(home.names().len(), 6);
    // 02:30 exists twice on 2027-10-31: 00:30 and 01:30 UTC.
    home.look("2027-10-30T12:00:00Z").await;
    home.look("2027-10-31T00:30:00Z").await;
    assert_eq!(home.names().len(), 8);
    home.look("2027-10-31T01:30:00Z").await;
    assert_eq!(home.names().len(), 8);
}

// Given a backup the owner started from the page and that is still being written, and another
//   one written by the command line at the same time
// When the nightly one is due
// Then it waits for the page's, is made after it, and the three are complete
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_nightly_backup_waits_for_the_one_made_by_hand() {
    let home = Arc::new(Home::new("2026-12-01T02:00:00Z").await);
    let slow = rusqlite::Connection::open(home.root.path().join("data/slow.db")).unwrap();
    slow.execute_batch("CREATE TABLE t(x); BEGIN EXCLUSIVE; INSERT INTO t VALUES (1);")
        .unwrap();
    let by_hand = tokio::spawn({
        let home = home.clone();
        async move { home.send("POST", PATH, None).await.status() }
    });
    while std::fs::read_dir(home.backups()).map_or(0, Iterator::count) == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let mut nightly = tokio::spawn({
        let home = home.clone();
        async move { home.look("2026-12-01T02:00:00Z").await }
    });
    let waited = tokio::time::timeout(Duration::from_millis(300), &mut nightly).await;
    assert!(waited.is_err());
    assert!(home.names().is_empty(), "nothing while one is written");
    let outside = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_assistant"))
        .arg("--home")
        .arg(home.root.path())
        .arg("backup")
        .arg(outside.path().join("cli"))
        .env_remove("ASSISTANT_HOME")
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    slow.execute_batch("COMMIT;").unwrap();
    assert_eq!(by_hand.await.unwrap(), StatusCode::CREATED);
    nightly.await.unwrap();
    assert!(command.wait().unwrap().success());
    assert_eq!(home.names().len(), 1);
    let listed = home.listed().await;
    let complete = listed["backups"].as_array().unwrap();
    assert_eq!(complete.len(), 2);
    assert!(complete.iter().all(|entry| entry["complete"] == true));
    let second_host = Engine::open(home.root.path().join("data/engine.db"));
    assert!(second_host.is_err(), "one host per home");
}

// Given three automatic backups and a fourth being written
// When the owner keeps two from now on, or turns them off, before it ends
// Then it completes; two are left in the first case, and nothing is deleted in the second
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_setting_changed_while_one_runs_is_the_one_applied_at_its_end() {
    for (enabled, keep, left) in [(true, 2, 2), (false, 2, 4)] {
        let home = Arc::new(Home::new("2026-12-01T02:00:00Z").await);
        for day in 1..=3 {
            home.look(&format!("2026-12-{day:02}T02:00:00Z")).await;
        }
        let slow = rusqlite::Connection::open(home.root.path().join("data/slow.db")).unwrap();
        slow.execute_batch("CREATE TABLE t(x); BEGIN EXCLUSIVE; INSERT INTO t VALUES (1);")
            .unwrap();
        let nightly = tokio::spawn({
            let home = home.clone();
            async move { home.look("2026-12-04T02:00:00Z").await }
        });
        while home.names().len() < 4 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(home.automatic().await["running"], true);
        assert_eq!(
            home.save(enabled, "03:00", keep).await.status(),
            StatusCode::OK
        );
        slow.execute_batch("COMMIT;").unwrap();
        nightly.await.unwrap();
        assert_eq!(home.names().len(), left);
        assert!(home.names().last().unwrap().contains("-20261204-"));
    }
}

// Given a home at the defaults, with a time zone already chosen
// When the owner saves other values, wrong ones, with a stale revision, then the defaults again
// Then a change applies at the next look without a restart and only then holds a key; wrong
//   values are refused by field; the key leaves with the last change, the other keys stay
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_settings_apply_without_a_restart_and_hold_a_key_only_when_changed() {
    let home = Home::new("2026-12-01T01:00:00Z").await;
    let file = home.root.path().join("config/assistant.json");
    std::fs::write(&file, r#"{"timezone":"Europe/Paris"}"#).unwrap();
    let stale = home.automatic().await["revision"].clone();
    assert_eq!(home.save(true, "03:00", 7).await.status(), StatusCode::OK);
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        r#"{"timezone":"Europe/Paris"}"#
    );
    let saved = body(home.save(true, "02:15", 2).await).await;
    assert_eq!(saved["at"], "02:15");
    assert_eq!(saved["next"], "2026-12-01T01:15:00Z");
    assert_eq!(
        home.assistant_json().unwrap(),
        json!({"timezone": "Europe/Paris",
            "backups": {"enabled": true, "at": "02:15", "keep": 2}})
    );
    AssistantDirs::under(home.root.path())
        .unwrap()
        .configured()
        .unwrap();
    home.look("2026-12-01T01:15:00Z").await;
    assert_eq!(home.names().len(), 1);

    for (write, field) in [
        (json!({"enabled": true, "at": "24:00", "keep": 7}), "/at"),
        (json!({"enabled": true, "at": "3:00", "keep": 7}), "/at"),
        (json!({"enabled": true, "at": "03:00", "keep": 0}), "/keep"),
        (json!({"enabled": true, "at": "03:00", "keep": 31}), "/keep"),
    ] {
        let mut write = write;
        write["revision"] = home.automatic().await["revision"].clone();
        let refused = home.send("PUT", PATH, Some(write)).await;
        assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
        assert_eq!(body(refused).await["errors"][0]["path"], field);
    }
    let write = json!({"revision": stale, "enabled": false, "at": "03:00", "keep": 7});
    let refused = home.send("PUT", PATH, Some(write)).await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    assert_eq!(body(refused).await["code"], "settings_changed");
    let refused = home.send("PUT", PATH, Some(json!({"keep": 7}))).await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);

    let off = body(home.save(false, "02:15", 2).await).await;
    assert_eq!(off["next"], Value::Null);
    home.look("2026-12-02T12:00:00Z").await;
    assert_eq!(home.names().len(), 1);
    home.save(true, "03:00", 7).await;
    assert_eq!(
        home.assistant_json().unwrap(),
        json!({"timezone": "Europe/Paris"})
    );
    home.look("2026-12-02T12:00:00Z").await;
    assert_eq!(home.names().len(), 2);
}

// Given an assistant.json written by hand with a wrong `backups` value
// When the host starts
// Then it is refused, naming the file and the field
#[test]
fn a_wrong_backups_value_is_refused_at_start() {
    let root = tempfile::tempdir().unwrap();
    let dirs = AssistantDirs::under(root.path()).unwrap();
    dirs.create().unwrap();
    for (value, field) in [
        (json!({"keep": 31}), "keep"),
        (json!({"at": "3h"}), "at"),
        (json!({"hour": 3}), "hour"),
        (json!(true), "backups"),
    ] {
        std::fs::write(
            dirs.config_dir.join("assistant.json"),
            json!({"backups": value}).to_string(),
        )
        .unwrap();
        let error = dirs.clone().configured().unwrap_err().to_string();
        assert!(
            error.contains("assistant.json") && error.contains(field),
            "{error}"
        );
    }
}

// Given a home with an automatic backup made today
// When that backup is restored and the copy started the same day
// Then the copy, whose own folder is empty, makes its own
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restored_home_starts_its_own_series() {
    let home = Home::new("2026-12-01T02:00:00Z").await;
    home.look("2026-12-01T02:00:00Z").await;
    home.look("2026-12-02T02:00:00Z").await;
    let newest = home.backups().join(&home.names()[1]);
    let root = tempfile::tempdir().unwrap();
    std::fs::remove_dir(root.path()).unwrap();
    assistant::restore::restore(&newest, root.path()).unwrap();
    let copy = Home::start(root, "2026-12-02T03:00:00Z").await;
    assert_eq!(copy.automatic().await["last_success"], Value::Null);
    copy.look("2026-12-02T03:00:00Z").await;
    assert_eq!(copy.names().len(), 1);
}

// Given a home without an automatic backup, then with one, the host running then stopped
// When health is read by the route and by the command line
// Then the time of the last success is absent, then given by both
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn health_carries_the_last_success() {
    let home = Home::new("2026-12-01T02:00:00Z").await;
    let health = "/api/v1/health/detail";
    let detail = body(home.send("GET", health, None).await).await;
    assert!(detail.get("last_automatic_backup").is_none(), "{detail}");
    home.look("2026-12-01T02:00:00Z").await;
    let detail = body(home.send("GET", health, None).await).await;
    assert_eq!(detail["last_automatic_backup"], "2026-12-01T02:00:00Z");
    let output = Command::new(env!("CARGO_BIN_EXE_assistant"))
        .arg("--home")
        .arg(home.root.path())
        .arg("health")
        .env_remove("ASSISTANT_HOME")
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["last_automatic_backup"], "2026-12-01T02:00:00Z");
}

/// A fake Bot API and the channel polling it over `home`.
struct Phone {
    server: MockServer,
    personas: PersonaHost,
    channel: assistant::telegram::TelegramChannel,
}

impl Phone {
    async fn new(home: &Home) -> Self {
        let dirs = AssistantDirs::under(home.root.path()).unwrap();
        std::fs::write(
            dirs.config_dir.join("telegram.json"),
            json!({"owner_user_id": 7, "chat_id": 7, "notify": {"enabled": true},
                "digest_at": null})
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            dirs.models_path(),
            json!({
                "providers": {"mock": {"base_url": "http://127.0.0.1:9/v1",
                    "api_key_env": "ASSISTANT_TEST_KEY_NEVER_SET", "headers": {},
                    "connect_timeout_ms": 2000, "request_timeout_ms": 20000}},
                "models": {"mock/mock-model": {"provider": "mock", "model": "mock-model",
                    "reasoning_history": "preserve", "context_window": 128000,
                    "supports_tools": true}}
            })
            .to_string(),
        )
        .unwrap();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(|request: &wiremock::Request| {
                let list = request.url.path().ends_with("/getUpdates");
                let result = if list { json!([]) } else { json!({}) };
                ResponseTemplate::new(200).set_body_json(json!({"ok": true, "result": result}))
            })
            .mount(&server)
            .await;
        let personas = PersonaHost::start(&dirs, None, &home.engine, Presence::Owner).unwrap();
        let channel = personas
            .telegram_at(Some("1:fake".into()), &server.uri(), Duration::ZERO)
            .unwrap()
            .unwrap()
            .with_engine(home.engine.clone())
            .with_backups(home.state.automatic_backups());
        Self {
            server,
            personas,
            channel,
        }
    }

    /// Polls once; every line sent so far about backups.
    async fn told(&self) -> Vec<String> {
        self.channel.poll_once().await.unwrap();
        self.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path().ends_with("/sendMessage"))
            .map(|request| {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                body["text"].as_str().unwrap().to_owned()
            })
            .filter(|text| text.contains("auvegarde"))
            .collect()
    }
}

// Given notifications on and a cause that makes every attempt fail
// When one attempt fails, then a second, then many more; then one succeeds and two fail again
// Then the owner is told at the second failure, once, with the reason and no path; and once
//   again for the new series
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_failures_in_a_row_are_told_once() {
    let home = Home::new("2026-12-01T02:00:00Z").await;
    let phone = Phone::new(&home).await;
    home.look("2026-12-01T02:00:00Z").await;
    assert!(phone.told().await.is_empty());
    let broken = home.break_copy();
    home.look("2026-12-02T02:00:00Z").await;
    assert!(phone.told().await.is_empty(), "one failure is not told");
    for hour in 3..9 {
        home.look(&format!("2026-12-02T0{hour}:00:00Z")).await;
        assert_eq!(phone.told().await.len(), 1, "{hour}");
    }
    let line = phone.told().await.remove(0);
    assert!(line.contains("2 échecs de suite"), "{line}");
    assert!(line.contains("01/12/2026 à 03:00"), "{line}");
    assert!(!line.contains(home.root.path().to_str().unwrap()), "{line}");
    std::fs::remove_file(&broken).unwrap();
    home.look("2026-12-02T10:00:00Z").await;
    assert_eq!(phone.told().await.len(), 1);
    home.break_copy();
    home.look("2026-12-03T02:00:00Z").await;
    home.look("2026-12-03T03:00:00Z").await;
    assert_eq!(phone.told().await.len(), 2);
    phone.personas.close().await;
}

// Given a backup made, then no look at all for three days (a loop that stopped, a copy that
//   never ends), or a machine that was off for a week, or backups turned off
// When the owner's channel polls
// Then the silence is told once, an hour after it reached three days; a host just started and
//   backups turned off are not a silence
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn three_days_without_a_success_are_told_once() {
    let home = Home::new("2026-12-01T02:00:00Z").await;
    let phone = Phone::new(&home).await;
    home.look("2026-12-01T02:00:00Z").await;
    phone.told().await;
    home.clock.advance(3 * DAY - HOUR);
    assert!(phone.told().await.is_empty());
    home.clock.advance(HOUR);
    assert!(phone.told().await.is_empty(), "the host may be catching up");
    home.clock.advance(HOUR);
    let told = phone.told().await;
    assert_eq!(told.len(), 1);
    assert!(told[0].contains("3 jours"), "{told:?}");
    home.clock.advance(DAY);
    assert_eq!(phone.told().await.len(), 1);
    phone.personas.close().await;
    drop(phone);

    let home = home.restart("2026-12-20T09:00:00Z").await;
    let phone = Phone::new(&home).await;
    assert!(phone.told().await.is_empty(), "off for two weeks");
    home.look("2026-12-20T09:01:00Z").await;
    home.clock.advance(2 * HOUR);
    assert!(phone.told().await.is_empty());
    home.save(false, "03:00", 7).await;
    home.look("2026-12-20T12:00:00Z").await;
    home.clock.advance(5 * DAY);
    phone.told().await;
    home.clock.advance(2 * HOUR);
    assert!(phone.told().await.is_empty());
    phone.personas.close().await;
}
