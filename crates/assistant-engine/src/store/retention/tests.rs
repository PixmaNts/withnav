//! The purge's rules on a real engine.db: which runs it may erase, what of them it blanks, what
//! it keeps, and that it can stop at any point.

use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use super::*;
use crate::test_support::clock::ControlledClock;

/// The clock of every test: 100 days after the epoch, so a run ended on day `n` is `100 - n`
/// days old.
fn day(n: i64) -> i64 {
    n * DAY_MS
}

const SECRET: &str = "contenu-confidentiel-9c41";

struct Home {
    dir: tempfile::TempDir,
    store: Store,
    clock: Arc<ControlledClock>,
    watch: Arc<ClockWatch>,
}

impl Home {
    /// The machine shows `wall` from now on, no time having passed.
    fn jump(&self, wall: i64) {
        self.clock
            .set_wall(UNIX_EPOCH + Duration::from_millis(wall as u64));
    }

    /// The engine restarts: its running time starts again, the database stays.
    fn restart(&mut self) {
        self.watch = Arc::new(ClockWatch::new(self.clock.clone()));
    }

    /// `n` days of an engine that keeps running, with its daily purge; the runs erased.
    async fn days(&self, n: i64) -> u64 {
        let mut erased = 0;
        for _ in 0..n {
            self.clock.advance(Duration::from_millis(DAY_MS as u64));
            erased += self.purge().await;
        }
        erased
    }

    async fn believed(&self) -> bool {
        self.store.observe_clock(self.watch.clone()).await.unwrap()
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("engine.db")
    }

    async fn sql(&self, sql: &str) {
        self.store.execute_batch_for_test(sql.to_owned()).await;
    }

    /// One run of workflow `w` started by its own event, with content in every column that holds
    /// some.
    async fn run(&self, id: &str, n: i64, state: &str, finished_at: Option<i64>) {
        let finished = finished_at.map_or("NULL".into(), |at| at.to_string());
        self.sql(&format!(
            "INSERT INTO event(admission_id,source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash,payload,evidence)
               VALUES ({n},'src','e{n}','demo.x',1,'external','2026-01-01T00:00:00Z',1,{n},'hash{n}','{{\"text\":\"{SECRET}\"}}','mail:{n}');
             INSERT INTO event_conflict(admission_id,original_hash,conflicting_hash,received,original_content,conflicting_content)
               VALUES ({n},'hash{n}','other',1,'{SECRET}','{SECRET}');
             INSERT INTO run(id,event_admission_id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms,failure_cause,finished_at)
               VALUES ('{id}',{n},'w',1,'{state}',{n},5,'cause',{finished});
             INSERT INTO node_result(run_id,node_id,iteration,result,masked_input,duration_ms)
               VALUES ('{id}','step',0,'\"{SECRET}\"','{SECRET}',12);
             INSERT INTO output(run_id,workflow_id,name,triggering_time,admission_sequence,schema_version,value)
               VALUES ('{id}','w','out',1,{n},1,'\"journal\"');
             INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state,message_id,sending_account,arguments,outcome)
               VALUES ('effect-{id}','{id}','send',0,0,'non_idempotent','sent','<m{n}>','me','{SECRET}','{SECRET}');
             INSERT INTO effect_checkpoint VALUES ('effect-{id}','{SECRET}','next',0,1);"
        ))
        .await;
    }

    fn rows(&self, sql: &str) -> Vec<String> {
        self.store
            .read(|tx| {
                tx.prepare(sql)?
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect()
            })
            .unwrap()
    }

    fn erased(&self) -> Vec<String> {
        self.rows("SELECT run_id FROM run_erasure ORDER BY run_id")
    }

    /// Every batch of one purge.
    async fn purge(&self) -> u64 {
        let Some(now) = self
            .store
            .date_ended_runs(self.watch.clone())
            .await
            .unwrap()
        else {
            return 0;
        };
        let mut erased = 0;
        let mut after = None;
        loop {
            let batch = self.store.erasable_runs(now, after).unwrap();
            let Some(last) = batch.last().cloned() else {
                break;
            };
            after = Some(last);
            erased += self
                .store
                .erase_runs(batch, self.watch.clone())
                .await
                .unwrap()
                .expect("the clock did not move");
        }
        self.store
            .finish_retention_pass(self.watch.clone())
            .await
            .unwrap();
        erased
    }
}

async fn home() -> Home {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("engine.db")).unwrap();
    let clock = Arc::new(ControlledClock::new(
        UNIX_EPOCH + Duration::from_millis(day(100) as u64),
    ));
    let watch = Arc::new(ClockWatch::new(clock.clone()));
    let home = Home {
        dir,
        store,
        clock,
        watch,
    };
    home.sql(
        "INSERT INTO definition_version VALUES ('workflow','w',1,'h','{\"steps\":[]}');
         INSERT INTO workflow(id,mode,state,active_version) VALUES ('w','parallel','enabled',1),('w2','parallel','enabled',NULL);
         INSERT INTO source(id,kind) VALUES ('src','test');",
    )
    .await;
    home
}

/// Every place of the database that still holds the secret text.
fn holding(home: &Home, id: &str) -> Vec<String> {
    let event = format!("admission_id=(SELECT event_admission_id FROM run WHERE id='{id}') AND");
    [
        format!("SELECT 'event' FROM event WHERE {event} payload IS NOT NULL"),
        format!("SELECT 'conflict' FROM event_conflict WHERE {event} (original_content IS NOT NULL OR conflicting_content IS NOT NULL)"),
        format!("SELECT 'result' FROM node_result WHERE run_id='{id}' AND result IS NOT NULL"),
        format!("SELECT 'input' FROM node_result WHERE run_id='{id}' AND masked_input IS NOT NULL"),
        format!("SELECT 'arguments' FROM effect WHERE run_id='{id}' AND arguments IS NOT NULL"),
        format!("SELECT 'outcome' FROM effect WHERE run_id='{id}' AND outcome IS NOT NULL"),
        format!("SELECT 'checkpoint' FROM effect_checkpoint WHERE effect_id='effect-{id}'"),
    ]
    .iter()
    .flat_map(|sql| home.rows(sql))
    .collect()
}

// Given runs ended 31, exactly 30 and 29 days ago, in every final state, and one of each state
//   that is not final although it carries an old end
// When the purge runs with the setting never saved
// Then only the final runs ended more than 30 days ago are erased
#[tokio::test]
async fn only_final_runs_ended_more_than_thirty_days_ago_are_erased_by_default() {
    let home = home().await;
    let finals = ["succeeded", "failed", "timed_out", "stopped", "cancelled"];
    let mut n = 0;
    let mut old = Vec::new();
    for state in finals {
        for (age, at) in [("old", day(70) - 1), ("edge", day(70)), ("new", day(71))] {
            n += 1;
            home.run(&format!("{state}-{age}"), n, state, Some(at))
                .await;
        }
        old.push(format!("{state}-old"));
    }
    for state in ["queued", "running", "waiting"] {
        n += 1;
        home.run(&format!("live-{state}"), n, state, Some(1)).await;
    }
    home.sql("INSERT INTO run(id,workflow_id,state,admission_sequence,finished_at) VALUES ('live-held','w','held',99,1);")
        .await;
    assert_eq!(home.purge().await, 5);
    old.sort();
    assert_eq!(home.erased(), old);
    assert_eq!(holding(&home, "failed-edge").len(), 7);
    assert_eq!(holding(&home, "live-waiting").len(), 7);
}

// Given an old finished run with content in every column
// When it is erased
// Then no content is left, in the rows or in the bytes of the database and its log, while the
//   run, its event's identity and digest, the conflict's digests, the path, the effect's
//   identity and the declared output are what they were
#[tokio::test]
async fn erasing_blanks_every_content_and_keeps_every_identity() {
    let home = home().await;
    home.run("r", 1, "failed", Some(day(1))).await;
    let kept = [
        "SELECT json_array(id,event_admission_id,workflow_id,definition_version,state,failure_cause,finished_at,admission_sequence) FROM run",
        "SELECT json_array(source_id,event_id,kind,kind_version,occurred,received,admission_sequence,content_hash,evidence) FROM event",
        "SELECT json_array(admission_id,original_hash,conflicting_hash,received) FROM event_conflict",
        "SELECT json_array(run_id,node_id,iteration,duration_ms) FROM node_result",
        "SELECT json_array(id,run_id,node_id,iteration,attempt,effect_class,state,message_id,sending_account) FROM effect",
        "SELECT json_array(run_id,workflow_id,name,triggering_time,value) FROM output",
    ]
    .map(|sql| (sql, home.rows(sql)));
    assert_eq!(home.purge().await, 1);
    assert_eq!(holding(&home, "r"), Vec::<String>::new());
    for (sql, before) in kept {
        assert_eq!(home.rows(sql), before, "{sql}");
    }
    assert!(home.store.truncate_wal().await.unwrap());
    for file in ["engine.db", "engine.db-wal"] {
        let bytes = std::fs::read(home.dir.path().join(file)).unwrap_or_default();
        assert!(
            !bytes
                .windows(SECRET.len())
                .any(|window| window == SECRET.as_bytes()),
            "{file} still holds erased content"
        );
    }
}

// Given old finished runs something still needs: a call being sent, an unknown outcome whose
//   incident is open or missing, an agent's tool call in doubt, a pending card, a waiting
//   caller, an open task the run created, an open incident naming the run, a live owning task
// When the purge runs, then the owner settles each, then it runs again
// Then nothing is erased the first time, and everything the second
#[tokio::test]
async fn a_run_something_still_needs_is_kept_until_it_is_settled() {
    let home = home().await;
    let ids = [
        "dispatching",
        "unknown",
        "unnamed",
        "agent",
        "card",
        "child",
        "created",
        "incident",
        "owned",
    ];
    for (n, id) in ids.iter().enumerate() {
        home.run(id, n as i64 + 1, "failed", Some(day(1))).await;
    }
    home.run("parent", 50, "waiting", None).await;
    let task = |id: &str, kind: &str, creator: &str| {
        format!(
            "INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,creator_id,required_rights,evidence)
             VALUES ('{id}','t','d','{kind}','c','todo','owner',{creator},'[]','[]');"
        )
    };
    let recovery = "'effect_recovery',NULL";
    home.sql(&format!(
        "UPDATE effect SET state='dispatching' WHERE id='effect-dispatching';
         {}{}{}{}{}
         UPDATE effect SET state='unknown',incident_task_id='effect-recovery:effect-unknown' WHERE id='effect-unknown';
         UPDATE effect SET state='unknown' WHERE id='effect-unnamed';
         INSERT INTO agent_call VALUES ('agent','step',1,0,'mail',0,1,1,'ok'),('agent','step',2,0,'mail',0,1,NULL,NULL),('agent','step',3,0,'mail',0,1,2,'interrupted');
         INSERT INTO card(id,request_id,run_id,node_id,iteration,binding,request,options,urgent,state,created_at,expires_at)
           VALUES ('c','c','card','step',0,'{}','{{}}','[]',0,'pending',1,2);
         INSERT INTO nested_call VALUES ('parent','step','child',1,1);
         UPDATE run SET owning_task_id='owner-task' WHERE id='owned';",
        task("effect-recovery:effect-unknown", "incident", recovery),
        task("effect-recovery:agent:agent:step:2", "incident", recovery),
        task("run:created:step:0", "task", "'workflow','w'"),
        task("workflow-failure:w:incident", "incident", "'workflow_failure',NULL"),
        task("owner-task", "task", "'owner',NULL"),
        "a".repeat(64),
    ))
    .await;
    assert_eq!(home.purge().await, 0, "{:?}", home.erased());
    assert_eq!(home.erased(), Vec::<String>::new());
    for id in ids {
        assert_eq!(holding(&home, id).len(), 7, "{id}");
    }

    home.sql(
        "UPDATE effect SET state='sent' WHERE id IN ('effect-dispatching','effect-unnamed');
         UPDATE task SET state='done',ever_terminal=1;
         UPDATE card SET state='expired';
         UPDATE run SET state='cancelled' WHERE id='parent';",
    )
    .await;
    assert_eq!(home.purge().await, ids.len() as u64);
    let mut all: Vec<String> = ids.map(str::to_owned).into();
    all.sort();
    assert_eq!(home.erased(), all);
}

// Given an event that started two runs, one old and one still waiting
// When the old one is erased, then the other ends and grows old
// Then the event's payload stays readable until both are erased
#[tokio::test]
async fn an_event_keeps_its_payload_while_one_of_its_runs_may_read_it() {
    let home = home().await;
    home.run("a", 1, "succeeded", Some(day(1))).await;
    home.sql("INSERT INTO run(id,event_admission_id,workflow_id,state,admission_sequence) VALUES ('b',1,'w2','held',1);")
        .await;
    assert_eq!(home.purge().await, 1);
    assert_eq!(holding(&home, "a"), ["event", "conflict"]);
    home.sql("UPDATE run SET state='cancelled',finished_at=2 WHERE id='b';")
        .await;
    assert_eq!(home.purge().await, 1);
    assert_eq!(holding(&home, "a"), Vec::<String>::new());
}

// Given a run whose content fills many pages
// When it is erased and as much new content is stored
// Then the freed pages are reused: the file does not grow
#[tokio::test]
async fn the_pages_of_erased_content_are_reused() {
    let home = home().await;
    home.run("old", 1, "succeeded", Some(day(1))).await;
    home.run("new", 2, "succeeded", Some(day(99))).await;
    let fill = |id: &str| {
        format!("UPDATE node_result SET result=hex(zeroblob(400000)) WHERE run_id='{id}';")
    };
    let pages = || home.rows("SELECT CAST(page_count AS TEXT) FROM pragma_page_count");
    home.sql(&fill("old")).await;
    let before = pages();
    assert_eq!(home.purge().await, 1);
    home.sql(&fill("new")).await;
    assert_eq!(pages(), before);
}

// Given an ended run that recorded no end, as one stopped on an unknown outcome
// When purges run on the day it is found, 30 days later and just after
// Then its age counts from the day it was found, and it is erased only by the last one
#[tokio::test]
async fn a_run_without_a_recorded_end_ages_from_the_first_purge_that_found_it() {
    let home = home().await;
    home.run("r", 1, "stopped", None).await;
    assert_eq!(home.purge().await, 0);
    assert_eq!(home.days(30).await, 0);
    home.clock.advance(Duration::from_millis(1));
    assert_eq!(home.purge().await, 1);
}

/// The database as a killed process leaves it: the files as they are now, log included.
fn crash_image(path: &Path, to: &Path) -> PathBuf {
    let copy = to.join("engine.db");
    std::fs::copy(path, &copy).unwrap();
    std::fs::copy(
        path.with_file_name("engine.db-wal"),
        to.join("engine.db-wal"),
    )
    .unwrap();
    copy
}

// Given 45 old runs and a purge killed after its first batch
// When the engine starts again on what the killed process left and purges
// Then the first batch is whole, the rest is erased without counting a run twice, the recorded
//   purge counts all 45, and another purge finds nothing
#[tokio::test]
async fn a_purge_killed_between_two_batches_resumes_where_it_stopped() {
    let home = home().await;
    for n in 1..=45 {
        home.run(&format!("r{n:02}"), n, "succeeded", Some(day(1)))
            .await;
    }
    let now = day(100);
    let batch = home.store.erasable_runs(now, None).unwrap();
    assert_eq!(batch.len(), BATCH_RUNS);
    let twice = [batch.clone(), batch].concat();
    assert_eq!(
        home.store
            .erase_runs(twice, home.watch.clone())
            .await
            .unwrap(),
        Some(BATCH_RUNS as u64)
    );
    assert_eq!(home.store.retention().unwrap().last, None);

    let left = tempfile::tempdir().unwrap();
    let store = Store::open(crash_image(&home.path(), left.path())).unwrap();
    let resumed = Home {
        dir: left,
        store,
        clock: home.clock.clone(),
        watch: Arc::new(ClockWatch::new(home.clock.clone())),
    };
    for id in resumed.erased() {
        assert_eq!(holding(&resumed, &id), Vec::<String>::new());
    }
    assert_eq!(resumed.erased().len(), BATCH_RUNS);
    assert_eq!(resumed.purge().await, 25);
    let record = resumed.store.retention().unwrap();
    assert_eq!(record.last, Some((now, 45)));
    assert_eq!(record.erased_runs, 45);
    assert_eq!(resumed.purge().await, 0);
    assert_eq!(resumed.store.retention().unwrap().last, Some((now, 0)));
    assert_eq!(resumed.store.retention().unwrap().erased_runs, 45);
}

// Given a purge that chose its batch
// When the owner turns the purge off, or a run is needed again, before the batch is erased
// Then nothing the setting or the need now protects is erased
#[tokio::test]
async fn a_batch_is_checked_again_when_it_is_erased() {
    let home = home().await;
    home.run("a", 1, "succeeded", Some(day(1))).await;
    home.run("b", 2, "succeeded", Some(day(1))).await;
    let batch = home.store.erasable_runs(day(100), None).unwrap();
    assert_eq!(batch, ["a", "b"]);
    home.sql("UPDATE effect SET state='dispatching' WHERE run_id='a';")
        .await;
    assert_eq!(
        home.store
            .erase_runs(batch, home.watch.clone())
            .await
            .unwrap(),
        Some(1)
    );
    assert_eq!(home.erased(), ["b"]);
    home.sql("UPDATE effect SET state='sent';").await;
    let batch = home.store.erasable_runs(day(100), None).unwrap();
    let off = Retention {
        enabled: false,
        days: 30,
    };
    assert_eq!(
        home.store
            .write_retention(0, off, 0, "owner".into(), home.watch.clone())
            .await
            .unwrap(),
        RetentionWrite::Applied
    );
    assert_eq!(
        home.store
            .erase_runs(batch, home.watch.clone())
            .await
            .unwrap(),
        Some(0)
    );
    assert_eq!(home.purge().await, 0);
    assert_eq!(home.erased(), ["b"]);
    assert_eq!(home.store.retention().unwrap().last, None);
}

// Given a home whose setting was never saved, with one run ended 10 days ago and one 40
// When the setting is written with a stale revision, shorter without and with the owner's
//   agreement to the number, longer, off and on again
// Then a stale or unconfirmed write changes nothing, each applied one moves only this setting's
//   revision and is audited, and an unreadable stored setting erases nothing
#[tokio::test]
async fn the_setting_is_checked_against_its_revision_and_a_shorter_one_asks_first() {
    let home = home().await;
    home.run("ten", 1, "succeeded", Some(day(90))).await;
    home.run("forty", 2, "succeeded", Some(day(60))).await;
    let write = async |revision: u64, enabled: bool, days: u64, confirmed: u64| {
        home.store
            .write_retention(
                revision,
                Retention { enabled, days },
                confirmed,
                "owner".into(),
                home.watch.clone(),
            )
            .await
            .unwrap()
    };
    assert_eq!(write(1, true, 60, 0).await, RetentionWrite::Stale);
    assert_eq!(write(0, true, 5, 0).await, RetentionWrite::Unconfirmed(2));
    assert_eq!(write(0, true, 5, 1).await, RetentionWrite::Unconfirmed(2));
    let untouched = home.store.retention().unwrap().stored;
    assert_eq!(
        (untouched.revision, untouched.retention),
        (0, Retention::default())
    );
    assert_eq!(write(0, true, 60, 0).await, RetentionWrite::Applied);
    assert_eq!(home.purge().await, 0);
    assert_eq!(write(1, false, 5, 0).await, RetentionWrite::Applied);
    assert_eq!(home.purge().await, 0);
    assert_eq!(write(2, true, 5, 0).await, RetentionWrite::Unconfirmed(2));
    assert_eq!(write(2, true, 30, 1).await, RetentionWrite::Applied);
    assert_eq!(home.purge().await, 1);
    assert_eq!(home.erased(), ["forty"]);
    assert_eq!(
        home.rows("SELECT revision || new_value FROM settings_audit WHERE key='retention' AND actor='owner' ORDER BY id"),
        [
            r#"1{"days":60,"enabled":true}"#,
            r#"2{"days":5,"enabled":false}"#,
            r#"3{"days":30,"enabled":true}"#
        ]
    );
    assert_eq!(
        home.rows("SELECT CAST(revision AS TEXT) FROM settings_revision"),
        ["0"],
        "the model catalogue's revision did not move"
    );

    home.sql("UPDATE setting SET value='{\"days\":0,\"enabled\":true}'; DELETE FROM run_erasure;")
        .await;
    assert!(home.store.erasable_runs(day(100), None).is_err());
    assert!(
        home.store
            .erase_runs(vec!["forty".into()], home.watch.clone())
            .await
            .is_err()
    );
    assert_eq!(home.erased(), Vec::<String>::new());
}

// Given more old runs than one transaction erases
// When a write is queued during the purge's first transaction
// Then it commits before the purge is over
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_queued_during_a_purge_does_not_wait_for_its_end() {
    let home = home().await;
    for n in 1..=60 {
        home.run(&format!("r{n:02}"), n, "succeeded", Some(day(1)))
            .await;
    }
    let (started, holding) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let store = home.store.clone();
    let hold = tokio::spawn(async move { store.hold_writer_for_test(started, held).await });
    holding.await.unwrap();
    let batch = home.store.erasable_runs(day(100), None).unwrap();
    let queued = home.store.enqueued_for_test();
    let store = home.store.clone();
    let watch = home.watch.clone();
    let first = tokio::spawn(async move { store.erase_runs(batch, watch).await.unwrap() });
    home.store.wait_enqueued_for_test(queued).await;
    let store = home.store.clone();
    let renewal = tokio::spawn(async move {
        store
            .write(|tx| {
                tx.query_row("SELECT count(*) FROM run_erasure", [], |r| {
                    r.get::<_, i64>(0)
                })
            })
            .await
            .unwrap()
    });
    home.store.wait_enqueued_for_test(queued + 1).await;
    release.send(()).unwrap();
    hold.await.unwrap();
    assert_eq!(first.await.unwrap(), Some(BATCH_RUNS as u64));
    assert_eq!(renewal.await.unwrap(), BATCH_RUNS as i64);
    assert_eq!(home.purge().await, 40);
}

// Given a run that ended yesterday and a purge that ran today
// When the machine's clock jumps a year ahead, as after a dead battery and before NTP
// Then nothing is erased
#[tokio::test]
async fn a_sudden_forward_jump_does_not_erase_recent_detail() {
    let home = home().await;
    home.run("recent", 1, "succeeded", Some(day(99))).await;
    assert_eq!(home.purge().await, 0);
    home.run("no-end", 2, "stopped", None).await;
    home.jump(day(465));
    assert_eq!(home.purge().await, 0);
    assert_eq!(home.erased(), Vec::<String>::new());
    assert_eq!(
        home.rows("SELECT run_id FROM run_end_seen"),
        Vec::<String>::new(),
        "a run without an end was dated with a wrong date"
    );
    let record = home.store.retention().unwrap();
    assert_eq!(record.last, Some((day(100), 0)), "no purge is recorded");
    assert_eq!(
        record.suspension,
        Some(Suspension {
            since: day(465),
            trusted_at: day(100)
        })
    );
}

// Given a batch chosen while the date was right
// When the clock jumps before the batch is erased
// Then the transaction that would erase it refuses
#[tokio::test]
async fn a_jump_between_the_choice_and_the_transaction_erases_nothing() {
    let home = home().await;
    home.run("old", 1, "succeeded", Some(day(1))).await;
    assert!(home.believed().await);
    let batch = home.store.erasable_runs(day(100), None).unwrap();
    assert_eq!(batch, ["old"]);
    home.jump(day(465));
    assert_eq!(
        home.store
            .erase_runs(batch, home.watch.clone())
            .await
            .unwrap(),
        None
    );
    assert_eq!(home.erased(), Vec::<String>::new());
}

// Given an engine whose last trusted date is day 100
// When it starts again 3 days later, a millisecond more, an hour back, a millisecond more, or
//   when it never stopped and 10 days passed between two readings
// Then the date is believed exactly within three days off, an hour back, and the running time
#[tokio::test]
async fn the_date_is_believed_within_the_time_that_can_have_passed() {
    for (wall, expected) in [
        (day(103), true),
        (day(103) + 1, false),
        (day(100) - 3_600_000, true),
        (day(100) - 3_600_001, false),
    ] {
        let mut home = home().await;
        assert!(home.believed().await);
        home.restart();
        home.jump(wall);
        assert_eq!(home.believed().await, expected, "{wall}");
    }
    let home = home().await;
    assert!(home.believed().await);
    home.clock.advance(Duration::from_millis(day(10) as u64));
    assert!(home.believed().await);
}

// Given a purge suspended by a jump
// When the engine runs 23 hours in three starts with a night off between them, the clock moves
//   again, and it then runs 24 hours in two starts
// Then only 24 hours of running on a date that stayed put resume it, and it erases again
#[tokio::test]
async fn a_date_that_stays_consistent_for_a_day_of_running_is_believed_again() {
    let mut home = home().await;
    home.run("old", 1, "succeeded", Some(day(1))).await;
    assert!(home.believed().await);
    let hours = async |home: &Home, n: usize| {
        let mut believed = false;
        for _ in 0..n {
            home.clock.advance(Duration::from_secs(3600));
            believed = home.believed().await;
        }
        believed
    };
    home.jump(day(465));
    assert!(!home.believed().await);
    for n in [10, 10, 3] {
        assert!(!hours(&home, n).await);
        home.restart();
        // Off, its clock going on: time that is not running time.
        home.clock.advance(Duration::from_secs(12 * 3600));
        assert!(!home.believed().await);
    }
    home.jump(day(200));
    assert!(
        !hours(&home, 1).await,
        "the clock moved: the count starts again"
    );
    assert!(!hours(&home, 12).await);
    home.restart();
    assert!(!home.believed().await);
    assert!(!hours(&home, 11).await);
    assert_eq!(home.purge().await, 0);
    assert!(hours(&home, 1).await);
    assert_eq!(home.store.retention().unwrap().suspension, None);
    assert_eq!(home.purge().await, 1);
}

// Given a purge suspended by a jump to day 465
// When the owner confirms another date, then the one shown after the clock was corrected, then
//   the one shown while the clock is there
// Then only the last is taken, and the purge goes on
#[tokio::test]
async fn the_owner_confirms_the_date_he_saw_and_only_that_one() {
    let home = home().await;
    home.run("old", 1, "succeeded", Some(day(1))).await;
    assert!(home.believed().await);
    home.jump(day(465));
    assert!(!home.believed().await);
    let confirm = async |seen: i64| {
        home.store
            .confirm_clock(seen, home.watch.clone())
            .await
            .unwrap()
    };
    assert!(!confirm(day(464)).await);
    home.jump(day(110));
    assert!(!confirm(day(465)).await, "the clock left the date shown");
    assert_eq!(home.purge().await, 0);
    home.clock.advance(Duration::from_secs(60));
    assert!(confirm(day(110)).await);
    assert_eq!(home.purge().await, 1);
    assert_eq!(home.store.retention().unwrap().suspension, None);
}

// Given a machine that boots with a date 40 days behind, runs a workflow, and is corrected:
//   before the clock was read again, or after the purge was suspended
// When the date is believed again
// Then the run it dated in the past counts from now, and is not erased as an old one
#[tokio::test]
async fn a_run_ended_while_the_clock_was_behind_is_not_taken_for_an_old_one() {
    for suspended in [false, true] {
        let home = home().await;
        assert!(home.believed().await);
        home.run("before", 1, "succeeded", Some(day(100))).await;
        home.sql("UPDATE run SET finished_sequence=1 WHERE id='before';")
            .await;
        assert!(home.believed().await);
        home.run("wrong", 2, "succeeded", Some(day(60))).await;
        home.sql("UPDATE run SET finished_sequence=2 WHERE id='wrong';")
            .await;
        if suspended {
            home.jump(day(60));
            assert!(!home.believed().await);
            home.jump(day(100));
            assert!(
                home.store
                    .confirm_clock(day(100), home.watch.clone())
                    .await
                    .unwrap()
            );
        }
        assert_eq!(home.purge().await, 0, "suspended: {suspended}");
        assert_eq!(
            home.rows("SELECT run_id FROM run_end_seen"),
            ["wrong"],
            "suspended: {suspended}"
        );
        assert_eq!(home.days(30).await, 0);
        assert_eq!(home.days(1).await, 2);
    }
}

// Given old runs, a purge that chose its batch, and a run stored on the first one's event just
//   before the batch is erased
// When the batch is erased
// Then the event keeps its payload for the new run, and the old run still loses its results
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_stored_on_the_same_event_during_a_batch_keeps_its_payload() {
    let home = home().await;
    home.run("a", 1, "succeeded", Some(day(1))).await;
    let (started, holding_writer) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let store = home.store.clone();
    let hold = tokio::spawn(async move { store.hold_writer_for_test(started, held).await });
    holding_writer.await.unwrap();
    let batch = home.store.erasable_runs(day(100), None).unwrap();
    let queued = home.store.enqueued_for_test();
    let store = home.store.clone();
    let admission = tokio::spawn(async move {
        store
            .execute_batch_for_test(
                "INSERT INTO run(id,event_admission_id,workflow_id,state,admission_sequence) VALUES ('b',1,'w2','held',2);"
                    .into(),
            )
            .await;
    });
    home.store.wait_enqueued_for_test(queued).await;
    let (store, watch) = (home.store.clone(), home.watch.clone());
    let erasing = tokio::spawn(async move { store.erase_runs(batch, watch).await.unwrap() });
    home.store.wait_enqueued_for_test(queued + 1).await;
    release.send(()).unwrap();
    hold.await.unwrap();
    admission.await.unwrap();
    assert_eq!(erasing.await.unwrap(), Some(1));
    assert_eq!(holding(&home, "a"), ["event", "conflict"]);
}

// Given 60 old runs and the daily purge under way
// When a second purge and the owner's save run at the same time
// Then the save is taken, each run is erased and counted once, and none is left
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_daily_purge_and_a_save_at_the_same_time_count_each_run_once() {
    let home = home().await;
    for n in 1..=60 {
        home.run(&format!("r{n:02}"), n, "succeeded", Some(day(1)))
            .await;
    }
    let shorter = Retention {
        enabled: true,
        days: 5,
    };
    let save = home
        .store
        .write_retention(0, shorter, 60, "owner".into(), home.watch.clone());
    let (daily, saved, again) = tokio::join!(home.purge(), save, home.purge());
    assert_eq!(saved.unwrap(), RetentionWrite::Applied);
    assert_eq!(daily + again, 60);
    assert_eq!(home.erased().len(), 60);
    assert_eq!(home.store.retention().unwrap().stored.retention, shorter);
    assert_eq!(home.purge().await, 0);
}
