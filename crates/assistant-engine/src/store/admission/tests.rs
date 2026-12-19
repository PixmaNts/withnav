#![allow(clippy::disallowed_macros)]
use super::*;
struct Plenty;
impl DiskProbe for Plenty {
    fn sample(&self, _: &std::path::Path) -> std::io::Result<super::super::disk::DiskSample> {
        Ok(super::super::disk::DiskSample {
            database_bytes: 1,
            available_bytes: u64::MAX,
        })
    }
}

#[tokio::test]
async fn disk_floor_refuses_before_event_or_callback() {
    struct Probe(bool);
    impl DiskProbe for Probe {
        fn sample(&self, _: &std::path::Path) -> std::io::Result<super::super::disk::DiskSample> {
            if self.0 {
                Err(std::io::Error::other("probe failed"))
            } else {
                Ok(super::super::disk::DiskSample {
                    database_bytes: 1,
                    available_bytes: 499_999_999,
                })
            }
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../migrations/event_workflow_run.sql"))
        .unwrap();
    db.execute_batch("CREATE TABLE fixture_credentials(id TEXT, version INTEGER, source_id TEXT, active INTEGER, accepts_new INTEGER); INSERT INTO source(id,kind) VALUES('s','webhook'); INSERT INTO fixture_credentials VALUES('key',1,'s',1,1);").unwrap();
    let store = Store::start_writer(path, db, 4).unwrap();
    let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
    for fail in [false, true] {
        let flag = called.clone();
        let result = store
            .admit_batch_with_probe(
                proof(),
                vec![ParsedEvent::parse(EVENT).unwrap()],
                Arc::new(TestClock(AtomicI64::new(1_000_000))),
                Arc::new(TestPolicy),
                Arc::new(Probe(fail)),
                move |_| flag.store(true, Ordering::SeqCst),
            )
            .await;
        assert!(matches!(result, Err(BatchError::DiskFloor(_))));
    }
    assert!(!called.load(Ordering::SeqCst));
    let db = open_reader(&store.path).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM event", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn internal_admission_outcomes_map_without_leaking_conflict_id() {
    assert_eq!(api_outcome(&Outcome::NewIdentity), None);
    assert_eq!(
        api_outcome(&Outcome::Unauthorized),
        Some(Admission::Unauthorized)
    );
    assert_eq!(
        api_outcome(&Outcome::InvalidNew(vec!["invalid_new_event".into()])),
        Some(Admission::Invalid {
            errors: vec!["invalid_new_event".into()]
        })
    );
    assert_eq!(
        api_outcome(&Outcome::Conflict(77)),
        Some(Admission::Conflict)
    );
    assert_eq!(
        api_outcome(&Outcome::Admitted(1)),
        Some(Admission::Admitted { admission_id: 1 })
    );
    assert_eq!(
        api_outcome(&Outcome::Duplicate(1)),
        Some(Admission::Duplicate { admission_id: 1 })
    );
}

#[tokio::test]
async fn admission_callback_preserves_validation_errors() {
    struct InvalidPolicy;
    impl Policy for InvalidPolicy {
        fn recheck(&self, _: &Transaction<'_>, _: &SourceProof, _: i64) -> rusqlite::Result<bool> {
            Ok(true)
        }
        fn accepts_new(
            &self,
            _: &Transaction<'_>,
            _: &str,
            _: &ParsedEvent,
            _: i64,
        ) -> rusqlite::Result<Vec<String>> {
            Ok(vec!["kind not allowed".into(), "payload mismatch".into()])
        }
        fn allowance_ms(&self, _: &Transaction<'_>, _: &str) -> rusqlite::Result<i64> {
            Ok(1)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../migrations/event_workflow_run.sql"))
        .unwrap();
    db.execute("INSERT INTO source(id,kind) VALUES ('s','webhook')", [])
        .unwrap();
    let store = Store::start_writer(path, db, 4).unwrap();
    let results = Arc::new(std::sync::Mutex::new(Vec::new()));
    let saved = results.clone();
    store
        .admit_batch_with_probe(
            proof(),
            vec![ParsedEvent::parse(EVENT).unwrap()],
            Arc::new(TestClock(AtomicI64::new(1_000_000))),
            Arc::new(InvalidPolicy),
            Arc::new(Plenty),
            move |out| *saved.lock().unwrap() = out.to_vec(),
        )
        .await
        .unwrap();
    assert_eq!(
        *results.lock().unwrap(),
        vec![Admission::Invalid {
            errors: vec!["kind not allowed".into(), "payload mismatch".into()]
        }]
    );
}
use crate::ports::clock::Wait;
use crate::store::{open_reader, open_writer};
use std::future::pending;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};

const EVENT: &[u8] = br#"{"id":"id1","kind":"mail.received@1","occurred":"2026-12-03T13:02:00Z","payload":{"b":2,"a":1}}"#;
const SAME: &[u8] = br#"{"payload":{"a":1,"b":2},"occurred":"2026-12-03T13:02:00Z","kind":"mail.received@1","id":"id1"}"#;
const CHANGED: &[u8] = br#"{"id":"id1","kind":"mail.received@1","occurred":"2026-12-03T13:02:00Z","payload":{"b":3,"a":1}}"#;

#[cfg(unix)]
#[tokio::test]
async fn disk_floor_refuses_changed_open_writer_identity_and_counts_real_wal() {
    use crate::store::disk::{DiskProbe, real::FilesystemProbe};
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    for case in ["file-link", "replacement", "directory-link"] {
        let root = dir.path().join(case);
        std::fs::create_dir_all(root.join("original")).unwrap();
        std::fs::create_dir_all(root.join("other")).unwrap();
        let target = root.join("original/engine.db");
        let other = root.join("other/engine.db");
        let initial = open_writer(&target).unwrap();
        initial
            .execute_batch(
                "CREATE TABLE marker(value TEXT); INSERT INTO marker VALUES ('original');",
            )
            .unwrap();
        let other_db = open_writer(&other).unwrap();
        other_db
            .execute_batch(
                "CREATE TABLE marker(value TEXT); INSERT INTO marker VALUES ('replacement');",
            )
            .unwrap();
        drop(other_db);
        let path = match case {
            "file-link" => {
                let p = root.join("engine.db");
                symlink(&target, &p).unwrap();
                p
            }
            "directory-link" => {
                let link = root.join("current");
                symlink(root.join("original"), &link).unwrap();
                link.join("engine.db")
            }
            _ => target.clone(),
        };
        drop(initial);
        let db = open_writer(&path).unwrap();
        db.execute_batch(include_str!("../migrations/event_workflow_run.sql"))
            .unwrap();
        db.execute_batch(include_str!("../migrations/definition_grant_settings.sql"))
            .unwrap();
        db.execute_batch("INSERT INTO source(id,kind) VALUES ('s','webhook');")
            .unwrap();
        let resolved = std::fs::canonicalize(&path).unwrap();
        let wal = resolved.with_file_name("engine.db-wal");
        assert!(
            std::fs::metadata(&wal).unwrap().len() > 0,
            "real SQLite WAL missing for {case}"
        );
        let sample = FilesystemProbe.sample(&path).unwrap();
        assert_eq!(
            sample.database_bytes,
            std::fs::metadata(&resolved).unwrap().len() + std::fs::metadata(&wal).unwrap().len()
        );
        let store = Store::start_writer(path.clone(), db, 4).unwrap();
        match case {
            "file-link" => {
                std::fs::remove_file(&path).unwrap();
                symlink(&other, &path).unwrap();
            }
            "directory-link" => {
                let link = root.join("current");
                std::fs::remove_file(&link).unwrap();
                symlink(root.join("other"), link).unwrap();
            }
            _ => {
                std::fs::rename(&target, root.join("original/saved.db")).unwrap();
                std::fs::rename(&other, &target).unwrap();
            }
        }
        let result = store
            .admit_batch_with_probe(
                proof(),
                vec![ParsedEvent::parse(EVENT).unwrap()],
                Arc::new(TestClock(AtomicI64::new(1_000_000))),
                Arc::new(TestPolicy),
                Arc::new(FilesystemProbe),
                |_| panic!("changed path must not acknowledge"),
            )
            .await;
        assert!(
            matches!(
                result,
                Err(BatchError::DiskFloor(DiskFloor::Unavailable(_)))
            ),
            "{case}: {result:?}"
        );
        let marker: String = store
            .write(|tx| tx.query_row("SELECT value FROM marker", [], |row| row.get(0)))
            .await
            .unwrap();
        assert_eq!(
            marker, "original",
            "writer must remain attached to the original file"
        );
    }
}

struct TestClock(AtomicI64);
impl Clock for TestClock {
    fn now(&self) -> std::time::SystemTime {
        UNIX_EPOCH + Duration::from_millis(self.0.load(Ordering::SeqCst) as u64)
    }
    fn monotonic_now(&self) -> Instant {
        Instant::now()
    }
    fn wait_until(&self, _: std::time::SystemTime) -> Wait<'_> {
        Box::pin(pending())
    }
    fn wait_until_monotonic(&self, _: Instant) -> Wait<'_> {
        Box::pin(pending())
    }
}
struct TestPolicy;
impl Policy for TestPolicy {
    fn allowance_ms(&self, _: &Transaction<'_>, _: &str) -> rusqlite::Result<i64> {
        Ok(180_000)
    }
    fn recheck(
        &self,
        tx: &Transaction<'_>,
        proof: &SourceProof,
        now: i64,
    ) -> rusqlite::Result<bool> {
        let active: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM fixture_credentials WHERE id=?1 AND version=?2 AND source_id=?3 AND active=1)", params![proof.credential_id,proof.credential_version,proof.source_id], |r| r.get(0))?;
        let _ = now;
        Ok(active)
    }
    fn accepts_new(
        &self,
        tx: &Transaction<'_>,
        source: &str,
        _: &ParsedEvent,
        _: i64,
    ) -> rusqlite::Result<Vec<String>> {
        let accepted: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM fixture_credentials WHERE source_id=?1 AND accepts_new=1)",
            [source],
            |r| r.get(0),
        )?;
        Ok(if accepted {
            vec![]
        } else {
            vec!["invalid_new_event".into()]
        })
    }
}
fn proof() -> SourceProof {
    SourceProof {
        source_id: "s".into(),
        credential_id: "key".into(),
        credential_version: 1,
        signed_at_seconds: Some(1000),
    }
}

#[tokio::test]
async fn admission_deduplicates_and_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../migrations/event_workflow_run.sql"))
        .unwrap();
    db.execute_batch("CREATE TABLE fixture_credentials(id TEXT, version INTEGER, source_id TEXT, active INTEGER, accepts_new INTEGER); INSERT INTO source(id,kind) VALUES('s','webhook'); INSERT INTO fixture_credentials VALUES('key',1,'s',1,0);").unwrap();
    let digest = ParsedEvent::parse(EVENT).unwrap().digest().to_owned();
    db.execute("INSERT INTO event (admission_id,source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash,payload) VALUES (1,'s','id1','mail.received',1,'external','2026-12-03T13:02:00Z',1,1,?1,'{}')", [digest]).unwrap();
    let store = Store::start_writer(path, db, 8).unwrap();
    let clock = Arc::new(TestClock(AtomicI64::new(1_000_000)));
    let policy = Arc::new(TestPolicy);
    let admit = |body: &[u8]| ParsedEvent::parse(body).unwrap();
    assert_eq!(
        store
            .admit_identity(proof(), admit(SAME), clock.clone(), policy.clone())
            .await
            .unwrap(),
        Outcome::Duplicate(1)
    );
    assert_eq!(
        store
            .admit_identity(proof(), admit(CHANGED), clock.clone(), policy.clone())
            .await
            .unwrap(),
        Outcome::Conflict(1)
    );
    let reader = open_reader(&store.path).unwrap();
    assert_eq!(
        reader
            .query_row("SELECT count(*) FROM event_conflict", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
    store
        .write(|tx| {
            tx.execute("UPDATE fixture_credentials SET active=0", [])?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(
        store
            .admit_identity(proof(), admit(SAME), clock.clone(), policy.clone())
            .await
            .unwrap(),
        Outcome::Unauthorized
    );
    assert_eq!(
        store
            .admit_identity(proof(), admit(CHANGED), clock.clone(), policy.clone())
            .await
            .unwrap(),
        Outcome::Unauthorized
    );
    let mut wrong_version = proof();
    wrong_version.credential_version = 2;
    assert_eq!(
        store
            .admit_identity(wrong_version, admit(SAME), clock.clone(), policy.clone())
            .await
            .unwrap(),
        Outcome::Unauthorized
    );
    store
        .write(|tx| {
            tx.execute("UPDATE fixture_credentials SET active=1", [])?;
            Ok(())
        })
        .await
        .unwrap();
    clock.0.store(1_300_001, Ordering::SeqCst);
    assert_eq!(
        store
            .admit_identity(proof(), admit(SAME), clock.clone(), policy.clone())
            .await
            .unwrap(),
        Outcome::Unauthorized
    );
    clock.0.store(699_999, Ordering::SeqCst);
    assert_eq!(
        store
            .admit_identity(proof(), admit(CHANGED), clock.clone(), policy.clone())
            .await
            .unwrap(),
        Outcome::Unauthorized
    );
    clock.0.store(700_000, Ordering::SeqCst);
    assert_eq!(
        store
            .admit_identity(proof(), admit(SAME), clock.clone(), policy.clone())
            .await
            .unwrap(),
        Outcome::Duplicate(1)
    );
    assert_eq!(
        reader
            .query_row("SELECT count(*) FROM event_conflict", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
    clock.0.store(1_000_000, Ordering::SeqCst);
    let new =
        br#"{"id":"new","kind":"mail.received@1","occurred":"2026-12-03T13:02:00Z","payload":{}}"#;
    assert_eq!(
        store
            .admit_identity(proof(), admit(new), clock.clone(), policy.clone())
            .await
            .unwrap(),
        Outcome::InvalidNew(vec!["invalid_new_event".into()])
    );
    store
        .write(|tx| {
            tx.execute("UPDATE fixture_credentials SET accepts_new=1", [])?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(
        store
            .admit_identity(proof(), admit(new), clock, policy)
            .await
            .unwrap(),
        Outcome::NewIdentity
    );
    assert_eq!(
        reader
            .query_row("SELECT count(*) FROM event", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn committed_duplicate_survives_policy_change_but_not_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../migrations/event_workflow_run.sql"))
        .unwrap();
    db.execute_batch("CREATE TABLE fixture_credentials(id TEXT, version INTEGER, source_id TEXT, active INTEGER, accepts_new INTEGER); INSERT INTO source(id,kind) VALUES('s','webhook'); INSERT INTO fixture_credentials VALUES('key',1,'s',1,1);").unwrap();
    db.execute_batch(include_str!("../migrations/definition_grant_settings.sql"))
        .unwrap();
    let store = Store::start_writer(path.clone(), db, 4).unwrap();
    let clock = Arc::new(TestClock(AtomicI64::new(1_000_000)));
    let policy = Arc::new(TestPolicy);
    let acknowledgements = Arc::new(std::sync::Mutex::new(Vec::new()));

    let received = acknowledgements.clone();
    let inspect = path.clone();
    store
        .admit_batch_with_probe(
            proof(),
            vec![ParsedEvent::parse(EVENT).unwrap()],
            clock.clone(),
            policy.clone(),
            Arc::new(Plenty),
            move |outcomes| {
                let db = open_reader(&inspect).unwrap();
                assert_eq!(
                    db.query_row(
                        "SELECT count(*) FROM event WHERE source_id='s' AND event_id='id1'",
                        [],
                        |r| r.get::<_, i64>(0)
                    )
                    .unwrap(),
                    1
                );
                received.lock().unwrap().extend_from_slice(outcomes);
            },
        )
        .await
        .unwrap();
    assert_eq!(
        *acknowledgements.lock().unwrap(),
        vec![Admission::Admitted { admission_id: 1 }]
    );

    store
        .write(|tx| {
            tx.execute("UPDATE fixture_credentials SET accepts_new=0", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let received = acknowledgements.clone();
    let inspect = path.clone();
    let fresh = br#"{"id":"fresh","kind":"mail.received@1","occurred":"2026-12-03T13:02:00Z","payload":{}}"#;
    store
        .admit_batch_with_probe(
            proof(),
            vec![
                ParsedEvent::parse(SAME).unwrap(),
                ParsedEvent::parse(fresh).unwrap(),
            ],
            clock.clone(),
            policy.clone(),
            Arc::new(Plenty),
            move |outcomes| {
                let db = open_reader(&inspect).unwrap();
                let changed: i64 = db
                    .query_row(
                        "SELECT accepts_new FROM fixture_credentials WHERE id='key'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(
                    changed, 0,
                    "policy change is committed before acknowledgement"
                );
                received.lock().unwrap().extend_from_slice(outcomes);
            },
        )
        .await
        .unwrap();
    assert_eq!(
        *acknowledgements.lock().unwrap(),
        vec![
            Admission::Admitted { admission_id: 1 },
            Admission::Duplicate { admission_id: 1 },
            Admission::Invalid {
                errors: vec!["invalid_new_event".into()]
            }
        ]
    );

    store
        .write(|tx| {
            tx.execute("UPDATE fixture_credentials SET active=0", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let received = acknowledgements.clone();
    let inspect = path.clone();
    store
        .admit_batch_with_probe(
            proof(),
            vec![ParsedEvent::parse(SAME).unwrap()],
            clock,
            policy,
            Arc::new(Plenty),
            move |outcomes| {
                let db = open_reader(&inspect).unwrap();
                let active: i64 = db
                    .query_row(
                        "SELECT active FROM fixture_credentials WHERE id='key'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(active, 0, "revocation is committed before acknowledgement");
                received.lock().unwrap().extend_from_slice(outcomes);
            },
        )
        .await
        .unwrap();
    assert_eq!(
        *acknowledgements.lock().unwrap(),
        vec![
            Admission::Admitted { admission_id: 1 },
            Admission::Duplicate { admission_id: 1 },
            Admission::Invalid {
                errors: vec!["invalid_new_event".into()]
            },
            Admission::Unauthorized
        ]
    );
    let db = open_reader(&path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT (SELECT count(*) FROM event), (SELECT count(*) FROM event_conflict)",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        )
        .unwrap(),
        (1, 0)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revocation_committed_ahead_of_queued_retry_denies_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../migrations/event_workflow_run.sql"))
        .unwrap();
    db.execute_batch("CREATE TABLE fixture_credentials(id TEXT, version INTEGER, source_id TEXT, active INTEGER, accepts_new INTEGER); INSERT INTO source(id,kind) VALUES('s','webhook'); INSERT INTO fixture_credentials VALUES('key',1,'s',1,1);").unwrap();
    let digest = ParsedEvent::parse(EVENT).unwrap().digest().to_owned();
    db.execute("INSERT INTO event (admission_id,source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash) VALUES (1,'s','id1','mail.received',1,'external','2026-12-03T13:02:00Z',1,1,?1)", [digest]).unwrap();
    let store = Store::start_writer(path, db, 2).unwrap();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let revoker = store.clone();
    let revoke = tokio::spawn(async move {
        revoker
            .write(move |tx| {
                tx.execute("UPDATE fixture_credentials SET active=0", [])?;
                let _ = entered_tx.send(());
                release_rx.recv().unwrap();
                Ok(())
            })
            .await
    });
    entered_rx.await.unwrap();
    let target = store.clone();
    let retry = tokio::spawn(async move {
        target
            .admit_identity(
                proof(),
                ParsedEvent::parse(SAME).unwrap(),
                Arc::new(TestClock(AtomicI64::new(1_000_000))),
                Arc::new(TestPolicy),
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while store.sender.capacity() == store.sender.max_capacity() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    release_tx.send(()).unwrap();
    revoke.await.unwrap().unwrap();
    assert_eq!(retry.await.unwrap().unwrap(), Outcome::Unauthorized);
}

#[test]
fn conflict_rolls_back_with_its_caller_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../migrations/event_workflow_run.sql"))
        .unwrap();
    db.execute_batch("CREATE TABLE fixture_credentials(id TEXT, version INTEGER, source_id TEXT, active INTEGER, accepts_new INTEGER); INSERT INTO source(id,kind) VALUES('s','webhook'); INSERT INTO fixture_credentials VALUES('key',1,'s',1,1);").unwrap();
    db.execute("INSERT INTO event (admission_id,source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash) VALUES (1,'s','id1','mail.received',1,'external','2026-12-03T13:02:00Z',1,1,?1)", [ParsedEvent::parse(EVENT).unwrap().digest()]).unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(
        resolve_identity(
            &tx,
            &proof(),
            &ParsedEvent::parse(CHANGED).unwrap(),
            1_000_000,
            &TestPolicy
        )
        .unwrap(),
        Outcome::Conflict(1)
    );
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM event_conflict", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn admission_fans_out_and_releases_held() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../migrations/event_workflow_run.sql"))
        .unwrap();
    db.execute_batch(include_str!("../migrations/definition_grant_settings.sql"))
        .unwrap();
    db.execute_batch("CREATE TABLE fixture_credentials(id TEXT, version INTEGER, source_id TEXT, active INTEGER, accepts_new INTEGER); INSERT INTO source(id,kind) VALUES('s','webhook'); INSERT INTO fixture_credentials VALUES('key',1,'s',1,1); INSERT INTO definition_version VALUES ('event_kind','mail.received',1,'fixture','{}'),('workflow','active',1,'fixture','{}'),('workflow','disabled',1,'fixture','{}'),('workflow','paused',1,'fixture','{}'); INSERT INTO persona(id,state) VALUES ('p','paused'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('active','parallel','enabled',1),('disabled','parallel','disabled',1); INSERT INTO workflow(id,persona_id,mode,state,active_version) VALUES ('paused','p','parallel','enabled',1); INSERT INTO subscription(kind,kind_version,workflow_id) VALUES ('mail.received',1,'active'),('mail.received',1,'disabled'),('mail.received',1,'paused');").unwrap();
    let store = Store::start_writer(path, db, 4).unwrap();
    let ack = Arc::new(std::sync::Mutex::new(Vec::new()));
    let result = ack.clone();
    store
        .admit_batch_with_probe(
            proof(),
            vec![
                ParsedEvent::parse(EVENT).unwrap(),
                ParsedEvent::parse(SAME).unwrap(),
            ],
            Arc::new(TestClock(AtomicI64::new(1_000_000))),
            Arc::new(TestPolicy),
            Arc::new(Plenty),
            move |outcomes| *result.lock().unwrap() = outcomes.to_vec(),
        )
        .await
        .unwrap();
    assert_eq!(
        *ack.lock().unwrap(),
        vec![
            Admission::Admitted { admission_id: 1 },
            Admission::Duplicate { admission_id: 1 }
        ]
    );
    let reader = open_reader(&store.path).unwrap();
    let rows = reader
        .prepare("SELECT workflow_id,state,definition_version FROM run ORDER BY workflow_id")
        .unwrap()
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<i64>>(2)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        rows,
        vec![
            ("active".into(), "queued".into(), Some(1)),
            ("disabled".into(), "held".into(), None),
            ("paused".into(), "held".into(), None)
        ]
    );
    store
        .write(|tx| {
            tx.execute(
                "UPDATE workflow SET state='enabled' WHERE id='disabled'",
                [],
            )?;
            assert_eq!(release_held(tx, "disabled", 180_000)?, 1);
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(
        reader
            .query_row(
                "SELECT state FROM run WHERE workflow_id='disabled'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "queued"
    );
    assert_eq!(reader.query_row("SELECT definition_version,remaining_allowance_ms FROM run WHERE workflow_id='disabled'", [], |r| Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).unwrap(), (1,180_000));
    store
        .write(|tx| {
            assert_eq!(release_held(tx, "paused", 100)?, 0);
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn failed_batch_rolls_back_events_and_skips_callback() {
    struct FailSecond;
    impl Policy for FailSecond {
        fn recheck(&self, _: &Transaction<'_>, _: &SourceProof, _: i64) -> rusqlite::Result<bool> {
            Ok(true)
        }
        fn accepts_new(
            &self,
            _: &Transaction<'_>,
            _: &str,
            event: &ParsedEvent,
            _: i64,
        ) -> rusqlite::Result<Vec<String>> {
            if event.envelope().id == "new" {
                Err(rusqlite::Error::InvalidQuery)
            } else {
                Ok(vec![])
            }
        }
        fn allowance_ms(&self, _: &Transaction<'_>, _: &str) -> rusqlite::Result<i64> {
            Ok(100)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../migrations/event_workflow_run.sql"))
        .unwrap();
    db.execute_batch(include_str!("../migrations/definition_grant_settings.sql"))
        .unwrap();
    db.execute_batch("INSERT INTO source(id,kind) VALUES('s','webhook'); INSERT INTO definition_version VALUES ('event_kind','mail.received',1,'fixture','{}'),('workflow','wf',1,'fixture','{}'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1); INSERT INTO subscription(kind,kind_version,workflow_id) VALUES ('mail.received',1,'wf');").unwrap();
    let store = Store::start_writer(path, db, 4).unwrap();
    let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = called.clone();
    let new =
        br#"{"id":"new","kind":"mail.received@1","occurred":"2026-12-03T13:02:00Z","payload":{}}"#;
    assert!(
        store
            .admit_batch_with_probe(
                proof(),
                vec![
                    ParsedEvent::parse(EVENT).unwrap(),
                    ParsedEvent::parse(new).unwrap()
                ],
                Arc::new(TestClock(AtomicI64::new(1_000_000))),
                Arc::new(FailSecond),
                Arc::new(Plenty),
                move |_| {
                    flag.store(true, Ordering::SeqCst);
                }
            )
            .await
            .is_err()
    );
    assert!(!called.load(Ordering::SeqCst));
    let db = open_reader(&store.path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT (SELECT count(*) FROM event),(SELECT count(*) FROM run)",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        )
        .unwrap(),
        (0, 0)
    );
}

#[tokio::test]
async fn batch_preserves_input_order_and_commits_duplicate_and_conflict_outcomes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../migrations/event_workflow_run.sql"))
        .unwrap();
    db.execute_batch(include_str!("../migrations/definition_grant_settings.sql"))
        .unwrap();
    db.execute_batch("CREATE TABLE fixture_credentials(id TEXT, version INTEGER, source_id TEXT, active INTEGER, accepts_new INTEGER); INSERT INTO source(id,kind) VALUES('s','webhook'); INSERT INTO fixture_credentials VALUES('key',1,'s',1,1);").unwrap();
    let store = Store::start_writer(path.clone(), db, 4).unwrap();
    let changed = CHANGED;
    let fresh = br#"{"id":"fresh","kind":"mail.received@1","occurred":"2026-12-03T13:02:00Z","payload":{}}"#;
    let acknowledged = Arc::new(std::sync::Mutex::new(Vec::new()));
    let saved = acknowledged.clone();
    store
        .admit_batch_with_probe(
            proof(),
            vec![
                ParsedEvent::parse(EVENT).unwrap(),
                ParsedEvent::parse(SAME).unwrap(),
                ParsedEvent::parse(changed).unwrap(),
                ParsedEvent::parse(fresh).unwrap(),
            ],
            Arc::new(TestClock(AtomicI64::new(1_000_000))),
            Arc::new(TestPolicy),
            Arc::new(Plenty),
            move |outcomes| *saved.lock().unwrap() = outcomes.to_vec(),
        )
        .await
        .unwrap();
    assert_eq!(
        *acknowledged.lock().unwrap(),
        vec![
            Admission::Admitted { admission_id: 1 },
            Admission::Duplicate { admission_id: 1 },
            Admission::Conflict,
            Admission::Admitted { admission_id: 2 },
        ]
    );
    let db = open_reader(&path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT (SELECT count(*) FROM event),(SELECT count(*) FROM event_conflict)",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        )
        .unwrap(),
        (2, 1)
    );
}

#[tokio::test]
async fn batch_rolls_back_prior_event_when_later_run_insert_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../migrations/event_workflow_run.sql"))
        .unwrap();
    db.execute_batch(include_str!("../migrations/definition_grant_settings.sql"))
        .unwrap();
    db.execute_batch("CREATE TABLE fixture_credentials(id TEXT, version INTEGER, source_id TEXT, active INTEGER, accepts_new INTEGER); INSERT INTO source(id,kind) VALUES('s','webhook'); INSERT INTO fixture_credentials VALUES('key',1,'s',1,1); INSERT INTO definition_version VALUES ('event_kind','mail.received',1,'fixture','{}'),('workflow','wf',1,'fixture','{}'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1); INSERT INTO subscription(kind,kind_version,workflow_id) VALUES ('mail.received',1,'wf'); CREATE TRIGGER fail_second_run BEFORE INSERT ON run WHEN NEW.event_admission_id=2 BEGIN SELECT RAISE(ABORT, 'injected late run failure'); END;").unwrap();
    let store = Store::start_writer(path.clone(), db, 4).unwrap();
    let later = br#"{"id":"later","kind":"mail.received@1","occurred":"2026-12-03T13:02:00Z","payload":{}}"#;
    let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = called.clone();
    let result = store
        .admit_batch_with_probe(
            proof(),
            vec![
                ParsedEvent::parse(EVENT).unwrap(),
                ParsedEvent::parse(later).unwrap(),
            ],
            Arc::new(TestClock(AtomicI64::new(1_000_000))),
            Arc::new(TestPolicy),
            Arc::new(Plenty),
            move |_| flag.store(true, Ordering::SeqCst),
        )
        .await;
    assert!(result.is_err());
    assert!(!called.load(Ordering::SeqCst));
    let db = open_reader(&path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT (SELECT count(*) FROM event),(SELECT count(*) FROM run)",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        )
        .unwrap(),
        (0, 0)
    );
}

#[tokio::test]
async fn admission_sequence_survives_deleting_newest_event() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../migrations/event_workflow_run.sql"))
        .unwrap();
    db.execute_batch(include_str!("../migrations/definition_grant_settings.sql"))
        .unwrap();
    db.execute_batch("CREATE TABLE fixture_credentials(id TEXT, version INTEGER, source_id TEXT, active INTEGER, accepts_new INTEGER); INSERT INTO source(id,kind) VALUES('s','webhook'); INSERT INTO fixture_credentials VALUES('key',1,'s',1,1); INSERT INTO event(admission_id,source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash) VALUES (10,'s','old','mail.received',1,'external','old',1,10,'digest'); DELETE FROM event WHERE admission_id=10;").unwrap();
    let store = Store::start_writer(path, db, 4).unwrap();
    let result = Arc::new(std::sync::Mutex::new(Vec::new()));
    let saved = result.clone();
    store
        .admit_batch_with_probe(
            proof(),
            vec![ParsedEvent::parse(EVENT).unwrap()],
            Arc::new(TestClock(AtomicI64::new(1_000_000))),
            Arc::new(TestPolicy),
            Arc::new(Plenty),
            move |out| *saved.lock().unwrap() = out.to_vec(),
        )
        .await
        .unwrap();
    assert_eq!(
        *result.lock().unwrap(),
        vec![Admission::Admitted { admission_id: 11 }]
    );
    let db = open_reader(&store.path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT admission_sequence FROM event WHERE admission_id=11",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        11
    );
}

#[test]
fn admission_atomic_across_process_stop() {
    use crate::test_support::crash_points::{kill_at_marker, park};
    use std::process::Command;
    const PATH: &str = "ASSISTANT_ADMISSION_CRASH_PATH";
    const STAGE: &str = "ASSISTANT_ADMISSION_CRASH_STAGE";
    if let Some(path) = std::env::var_os(PATH) {
        let path = std::path::PathBuf::from(path);
        let stage = std::env::var(STAGE).unwrap();
        let mut db = open_writer(&path).unwrap();
        if stage == "before" {
            db.update_hook(Some(
                |action: rusqlite::hooks::Action, db: &str, table: &str, _: i64| {
                    if action == rusqlite::hooks::Action::SQLITE_INSERT
                        && db == "main"
                        && table == "run"
                    {
                        park("ADMISSION_BEFORE_COMMIT").unwrap();
                    }
                },
            ))
            .unwrap();
        }
        let store = Store::start_writer(path, db, 4).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime
            .block_on(store.admit_batch_with_probe(
                proof(),
                vec![ParsedEvent::parse(EVENT).unwrap()],
                Arc::new(TestClock(AtomicI64::new(1_000_000))),
                Arc::new(TestPolicy),
                Arc::new(Plenty),
                |_| {
                    park("ADMISSION_AFTER_COMMIT").unwrap();
                },
            ))
            .unwrap();
        panic!("fixture was not stopped");
    }
    for stage in ["before", "after"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.db");
        let db = open_writer(&path).unwrap();
        db.execute_batch(include_str!("../migrations/event_workflow_run.sql"))
            .unwrap();
        db.execute_batch(include_str!("../migrations/definition_grant_settings.sql"))
            .unwrap();
        db.execute_batch("CREATE TABLE fixture_credentials(id TEXT, version INTEGER, source_id TEXT, active INTEGER, accepts_new INTEGER); INSERT INTO source(id,kind) VALUES('s','webhook'); INSERT INTO fixture_credentials VALUES('key',1,'s',1,1); INSERT INTO definition_version VALUES ('event_kind','mail.received',1,'fixture','{}'),('workflow','wf',1,'fixture','{}'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1); INSERT INTO subscription(kind,kind_version,workflow_id) VALUES ('mail.received',1,'wf');").unwrap();
        drop(db);
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "store::admission::tests::admission_atomic_across_process_stop",
                "--nocapture",
            ])
            .env(PATH, &path)
            .env(STAGE, stage);
        kill_at_marker(
            &mut child,
            if stage == "before" {
                "ADMISSION_BEFORE_COMMIT"
            } else {
                "ADMISSION_AFTER_COMMIT"
            },
        );
        let db = open_writer(&path).unwrap();
        let counts = db
            .query_row(
                "SELECT (SELECT count(*) FROM event),(SELECT count(*) FROM run)",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .unwrap();
        assert_eq!(counts, if stage == "before" { (0, 0) } else { (1, 1) });
        drop(db);
        let db = open_writer(&path).unwrap();
        let store = Store::start_writer(path, db, 4).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let ack = Arc::new(std::sync::Mutex::new(Vec::new()));
        let saved = ack.clone();
        runtime
            .block_on(store.admit_batch_with_probe(
                proof(),
                vec![ParsedEvent::parse(EVENT).unwrap()],
                Arc::new(TestClock(AtomicI64::new(1_000_000))),
                Arc::new(TestPolicy),
                Arc::new(Plenty),
                move |results| *saved.lock().unwrap() = results.to_vec(),
            ))
            .unwrap();
        assert_eq!(
            *ack.lock().unwrap(),
            vec![if stage == "before" {
                Admission::Admitted { admission_id: 1 }
            } else {
                Admission::Duplicate { admission_id: 1 }
            }]
        );
        let db = open_reader(&store.path).unwrap();
        assert_eq!(
            db.query_row(
                "SELECT (SELECT count(*) FROM event),(SELECT count(*) FROM run)",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            )
            .unwrap(),
            (1, 1)
        );
    }
}
