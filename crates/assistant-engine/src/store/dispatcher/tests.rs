use super::*;
use crate::store::{open_reader, open_writer};
use crate::test_support::clock::ControlledClock;
use std::sync::Mutex;
use std::time::{Duration, UNIX_EPOCH};

struct FakePolicy;
impl Policy for FakePolicy {
    fn rights(&self, tx: &Transaction<'_>, persona: &str, _: &str) -> rusqlite::Result<bool> {
        tx.query_row(
            "SELECT allowed FROM fixture_rights WHERE persona=?1",
            [persona],
            |r| r.get(0),
        )
    }
    fn within_budget(&self, _: &Transaction<'_>, _: &str, _: &str) -> rusqlite::Result<bool> {
        Ok(true)
    }
}

#[derive(Default)]
struct FakeSessions(Mutex<Vec<Reservation>>);
impl Sessions for FakeSessions {
    type Error = ();
    fn start(
        &self,
        reservation: Reservation,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), ()>> + Send + '_>> {
        Box::pin(async move {
            self.0.lock().unwrap().push(reservation);
            Ok(())
        })
    }
}

fn request(id: &str, session: &str) -> Request {
    Request {
        task_id: id.into(),
        expected_revision: 0,
        session_id: session.into(),
        coordinator: "coord".into(),
        usage_bucket: "hour".into(),
        lease_ms: 100,
    }
}

#[tokio::test]
async fn start_marker_rejects_superseded_or_repeated_generation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../migrations/task.sql"))
        .unwrap();
    db.execute_batch(include_str!("../migrations/dispatcher.sql"))
        .unwrap();
    db.execute_batch("CREATE TABLE persona(id TEXT PRIMARY KEY,state TEXT NOT NULL); CREATE TABLE fixture_rights(persona TEXT PRIMARY KEY,allowed INTEGER NOT NULL); INSERT INTO persona VALUES ('p','enabled'); INSERT INTO fixture_rights VALUES ('p',1); INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,required_rights,evidence) VALUES ('t','t','d','task','x','todo','persona','p','owner','[]','[]');").unwrap();
    let store = Store::start_writer(path.clone(), db, 4).unwrap();
    let clock = Arc::new(ControlledClock::new(
        UNIX_EPOCH + Duration::from_millis(1000),
    ));
    let Decision::Reserved(reservation) = store
        .reserve_task(request("t", "s"), clock.clone(), Arc::new(FakePolicy))
        .await
        .unwrap()
    else {
        panic!("reservation expected")
    };
    let mut wrong = reservation.clone();
    wrong.generation += 1;
    assert!(!store.mark_started(wrong, clock.clone()).await.unwrap());
    clock.advance(Duration::from_millis(100));
    assert!(
        !store
            .mark_started(reservation.clone(), clock.clone())
            .await
            .unwrap()
    );
    let reader = open_reader(&path).unwrap();
    assert_eq!(
        reader
            .query_row("SELECT started FROM dispatcher_reservation", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    clock.set_wall(UNIX_EPOCH + Duration::from_millis(1000));
    assert!(
        store
            .mark_started(reservation.clone(), clock.clone())
            .await
            .unwrap()
    );
    assert!(
        !store
            .mark_started(reservation, clock.clone())
            .await
            .unwrap()
    );
    let reader = open_reader(&path).unwrap();
    assert_eq!(
        reader
            .query_row("SELECT started FROM dispatcher_reservation", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn unstarted_reservation_returns_todo_and_refunds_original_bucket_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../migrations/task.sql"))
        .unwrap();
    db.execute_batch(include_str!("../migrations/dispatcher.sql"))
        .unwrap();
    db.execute_batch("CREATE TABLE persona(id TEXT PRIMARY KEY,state TEXT NOT NULL); CREATE TABLE fixture_rights(persona TEXT PRIMARY KEY,allowed INTEGER NOT NULL); INSERT INTO persona VALUES ('p','enabled'); INSERT INTO fixture_rights VALUES ('p',1); INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,required_rights,evidence) VALUES ('t','t','d','task','x','todo','persona','p','owner','[]','[]');").unwrap();
    let store = Store::start_writer(path.clone(), db, 4).unwrap();
    let clock = Arc::new(ControlledClock::new(
        UNIX_EPOCH + Duration::from_millis(1000),
    ));
    let Decision::Reserved(reservation) = store
        .reserve_task(request("t", "s"), clock, Arc::new(FakePolicy))
        .await
        .unwrap()
    else {
        panic!("reservation expected")
    };
    assert!(store.recover_unstarted(reservation.clone()).await.unwrap());
    assert!(!store.recover_unstarted(reservation).await.unwrap());
    let reader = open_reader(&path).unwrap();
    let state: (String, Option<String>, i64) = reader
        .query_row(
            "SELECT state,lock_owner,last_lock_generation FROM task WHERE id='t'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(state, ("todo".into(), None, 1));
    assert_eq!(
        reader
            .query_row(
                "SELECT deliveries FROM dispatcher_usage WHERE persona_id='p' AND bucket='hour'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    assert_eq!(
        reader
            .query_row("SELECT count(*) FROM dispatcher_reservation", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn dispatch_race_delivers_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../migrations/task.sql"))
        .unwrap();
    db.execute_batch(include_str!("../migrations/dispatcher.sql"))
        .unwrap();
    db.execute_batch("CREATE TABLE persona(id TEXT PRIMARY KEY,state TEXT NOT NULL); CREATE TABLE fixture_rights(persona TEXT PRIMARY KEY,allowed INTEGER NOT NULL); INSERT INTO persona VALUES ('p','enabled'); INSERT INTO fixture_rights VALUES ('p',1); INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,required_rights,evidence) VALUES ('t','t','d','task','x','todo','persona','p','owner','[]','[]');").unwrap();
    let store = Store::start_writer(path.clone(), db, 4).unwrap();
    let sessions = FakeSessions::default();
    let clock = Arc::new(ControlledClock::new(
        UNIX_EPOCH + Duration::from_millis(1000),
    ));
    let (a, b) = tokio::join!(
        store.dispatch(
            request("t", "s1"),
            clock.clone(),
            Arc::new(FakePolicy),
            &sessions
        ),
        store.dispatch(request("t", "s2"), clock, Arc::new(FakePolicy), &sessions)
    );
    assert_eq!(
        [a.unwrap(), b.unwrap()]
            .iter()
            .filter(|d| matches!(d, Decision::Reserved(_)))
            .count(),
        1
    );
    assert_eq!(sessions.0.lock().unwrap().len(), 1);
    let reader = open_reader(&path).unwrap();
    let counts: (i64,i64) = reader.query_row("SELECT (SELECT count(*) FROM dispatcher_reservation),(SELECT sum(deliveries) FROM dispatcher_usage)", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(counts, (1, 1));
}

#[tokio::test]
async fn revoked_assignee_reassigned_to_coordinator() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../migrations/task.sql"))
        .unwrap();
    db.execute_batch(include_str!("../migrations/dispatcher.sql"))
        .unwrap();
    db.execute_batch("CREATE TABLE persona(id TEXT PRIMARY KEY,state TEXT NOT NULL); CREATE TABLE fixture_rights(persona TEXT PRIMARY KEY,allowed INTEGER NOT NULL); INSERT INTO persona VALUES ('p','enabled'); INSERT INTO fixture_rights VALUES ('p',0); INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,required_rights,evidence) VALUES ('t','t','d','task','x','todo','persona','p','owner','[]','[]');").unwrap();
    let store = Store::start_writer(path.clone(), db, 4).unwrap();
    let sessions = FakeSessions::default();
    let clock = Arc::new(ControlledClock::new(
        UNIX_EPOCH + Duration::from_millis(1000),
    ));
    assert_eq!(
        store
            .dispatch(request("t", "s"), clock, Arc::new(FakePolicy), &sessions)
            .await
            .unwrap(),
        Decision::Reassigned
    );
    assert!(sessions.0.lock().unwrap().is_empty());
    let reader = open_reader(&path).unwrap();
    assert_eq!(
        reader
            .query_row("SELECT assignee_id FROM task WHERE id='t'", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "coord"
    );
}
