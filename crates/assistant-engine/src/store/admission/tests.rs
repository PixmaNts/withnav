#![allow(clippy::disallowed_macros)]
use super::*;
use crate::store::{open_reader, open_writer};
use std::sync::atomic::{AtomicI64, Ordering};

const EVENT: &[u8] = br#"{"id":"id1","kind":"mail.received@1","occurred":"2026-12-03T13:02:00Z","payload":{"b":2,"a":1}}"#;
const SAME: &[u8] = br#"{"payload":{"a":1,"b":2},"occurred":"2026-12-03T13:02:00Z","kind":"mail.received@1","id":"id1"}"#;
const CHANGED: &[u8] = br#"{"id":"id1","kind":"mail.received@1","occurred":"2026-12-03T13:02:00Z","payload":{"b":3,"a":1}}"#;

struct TestClock(AtomicI64);
impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}
struct TestPolicy;
impl Policy for TestPolicy {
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
    ) -> rusqlite::Result<bool> {
        tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM fixture_credentials WHERE source_id=?1 AND accepts_new=1)",
            [source],
            |r| r.get(0),
        )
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
        Outcome::InvalidNew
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
