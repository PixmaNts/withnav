#![allow(clippy::disallowed_macros)]
use super::worker::claim_loop;
use super::*;
use crate::store::{checkpoint::Checkpoint, open_reader, open_writer};
use std::sync::atomic::{AtomicI64, Ordering};

struct Time(AtomicI64);
impl Clock for Time {
    fn now_ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}
struct Limit;
impl Limits for Limit {
    fn parallel_limit(&self, _: &str) -> Option<u32> {
        Some(2)
    }
}

fn fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    for sql in [
        include_str!("../migrations/event_workflow_run.sql"),
        include_str!("../migrations/node_effect_output.sql"),
        include_str!("../migrations/definition_grant_settings.sql"),
    ] {
        db.execute_batch(sql).unwrap();
    }
    db.execute_batch("INSERT INTO definition_version VALUES ('workflow','wf',1,'fixture','{}'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1); INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms,next_node) VALUES ('r1','wf',1,'queued',1,100,'first'),('r2','wf',1,'queued',2,100,'first'),('r3','wf',1,'queued',3,100,'first');").unwrap();
    let store = Store::start_writer(path, db, 8).unwrap();
    (dir, store)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claim_generation_fences_superseded_worker() {
    let (_dir, store) = fixture();
    let clock = Arc::new(Time(AtomicI64::new(10)));
    let limits = Arc::new(Limit);
    let (a, b) = tokio::join!(
        store.claim_next("a".into(), 10, clock.clone(), limits.clone()),
        store.claim_next("b".into(), 10, clock.clone(), limits.clone())
    );
    let mut claims = [a.unwrap().unwrap(), b.unwrap().unwrap()];
    claims.sort_by(|a, b| a.run_id.cmp(&b.run_id));
    assert_eq!((&*claims[0].run_id, &*claims[1].run_id), ("r1", "r2"));
    assert!(
        store
            .claim_next("c".into(), 10, clock.clone(), limits.clone())
            .await
            .unwrap()
            .is_none()
    );
    let old = claims[0].clone();
    assert_eq!((old.claim.generation, old.claim.expires_at), (1, 20));
    clock.0.store(11, Ordering::SeqCst);
    assert!(
        store
            .renew_claim(old.run_id.clone(), old.claim.clone(), 5, clock.clone())
            .await
            .unwrap()
    );
    assert_eq!(
        open_reader(&store.path)
            .unwrap()
            .query_row("SELECT claim_expiry FROM run WHERE id='r1'", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        20
    );
    assert!(
        store
            .renew_claim(old.run_id.clone(), old.claim.clone(), 20, clock.clone())
            .await
            .unwrap()
    );
    assert_eq!(
        open_reader(&store.path)
            .unwrap()
            .query_row("SELECT claim_expiry FROM run WHERE id='r1'", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        31
    );
    clock.0.store(31, Ordering::SeqCst);
    // Recovery must classify in-flight effects before it requeues an expired run.
    // This fixture has no effects; production recovery belongs to its own lane.
    store
        .write(|tx| {
            tx.execute(
                "UPDATE run SET state='queued', claim_owner=NULL, claim_expiry=NULL WHERE id='r1'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let new = store
        .claim_next("a".into(), 10, clock.clone(), limits.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!((new.run_id.as_str(), new.claim.generation), ("r1", 2));
    assert!(
        !new.claim
            .permits(&old.claim.owner, old.claim.generation, 31)
    );
    assert!(
        !store
            .renew_claim(old.run_id.clone(), old.claim.clone(), 20, clock.clone())
            .await
            .unwrap()
    );
    let checkpoint = |claim: &Claim| Checkpoint {
        run_id: "r1".into(),
        owner: claim.owner.clone(),
        generation: claim.generation,
        node_id: "first".into(),
        iteration: 0,
        result: "{}".into(),
        next_node: "second".into(),
        remaining_ms: 90,
    };
    assert!(
        !store
            .checkpoint(checkpoint(&old.claim), clock.clone())
            .await
            .unwrap()
    );
    assert!(
        store
            .checkpoint(checkpoint(&new.claim), clock.clone())
            .await
            .unwrap()
    );
    let reader = open_reader(&store.path).unwrap();
    assert_eq!(
        reader
            .query_row(
                "SELECT count(*) FROM node_result WHERE run_id='r1'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn worker_loop_obeys_queued_turn_and_stops_when_none_eligible() {
    let (_dir, store) = fixture();
    store
        .write(|tx| {
            tx.execute("UPDATE workflow SET mode='queued' WHERE id='wf'", [])?;
            tx.execute("UPDATE run SET state='waiting' WHERE id='r1'", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let clock = Arc::new(Time(AtomicI64::new(1)));
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let out = seen.clone();
    claim_loop(
        &store,
        "worker",
        10,
        clock.clone(),
        Arc::new(Limit),
        move |claim| {
            out.lock().unwrap().push(claim.run_id);
            async {}
        },
    )
    .await
    .unwrap();
    assert!(seen.lock().unwrap().is_empty());
    store
        .write(|tx| {
            tx.execute("UPDATE run SET state='succeeded' WHERE id='r1'", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let out = seen.clone();
    claim_loop(&store, "worker", 10, clock, Arc::new(Limit), move |claim| {
        out.lock().unwrap().push(claim.run_id);
        async {}
    })
    .await
    .unwrap();
    assert_eq!(&*seen.lock().unwrap(), &["r2"]);
}

#[tokio::test]
async fn unavailable_limits_and_exhausted_generations_do_not_starve_other_workflows() {
    struct Selective;
    impl Limits for Selective {
        fn parallel_limit(&self, workflow: &str) -> Option<u32> {
            (workflow != "wf").then_some(1)
        }
    }
    let (_dir, store) = fixture();
    store.write(|tx| {
        tx.execute_batch("INSERT INTO definition_version VALUES ('workflow','wf2',1,'fixture','{}'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf2','parallel','enabled',1); INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms) VALUES ('other','wf2',1,'queued',4,100);")?;
        Ok(())
    }).await.unwrap();
    let clock = Arc::new(Time(AtomicI64::new(10)));
    let selected = store
        .claim_next("w".into(), 10, clock.clone(), Arc::new(Selective))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selected.run_id, "other");
    store.write(|tx| {
        tx.execute("UPDATE run SET claim_generation=?1 WHERE id IN ('r1','r2','r3')", [i64::MAX])?;
        tx.execute("UPDATE run SET state='queued', claim_owner=NULL, claim_expiry=NULL WHERE id='other'", [])?;
        Ok(())
    }).await.unwrap();
    let selected = store
        .claim_next("w".into(), 10, clock, Arc::new(Limit))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selected.run_id, "other");
}
