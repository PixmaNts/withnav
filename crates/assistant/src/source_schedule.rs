//! The schedule loop for installed HTTP input sources: each active source's due occurrence is
//! claimed in the store (advancing its cursor), then run in a spawned task bounded to a few
//! sources at once so one slow fetch never blocks the others.
//!
//! A stopped source is never claimed; a claimed occurrence binds the generation and version it
//! was claimed at, so a queued run fetches nothing after a stop or a replacement approval, and a
//! result already in flight is refused at admission. A stopped source runs again only after a new
//! version is approved, which advances the generation and restarts its schedule.

use std::sync::Arc;
use std::time::Duration;

use assistant_engine::Engine;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

use crate::source_fetch::{ProductionTransport, fetch_once};
use crate::source_run::{FetchBox, SourceRun, run_source_once};

/// The most source runs that may fetch or transform at once.
pub(crate) const MAX_CONCURRENT_SOURCE_RUNS: usize = 2;
/// How often the loop scans the active sources for due occurrences.
const SCAN_INTERVAL: Duration = Duration::from_secs(15);

/// One fetch attempt for source `source_id`'s URL.
pub(crate) type SourceFetch = Arc<dyn Fn(&str, String) -> FetchBox + Send + Sync>;

/// The production fetch: the broker's one GET through the production transport.
pub(crate) fn production_fetch() -> SourceFetch {
    Arc::new(|_, url| Box::pin(async move { fetch_once(&url, &ProductionTransport).await }))
}

/// One scan: for each active HTTP input source whose schedule has a due occurrence, claim it in
/// the store and spawn its run, bounded by `permits`. Returns the spawned tasks' handles.
pub(crate) async fn tick_sources(
    engine: &Engine,
    fetch: &SourceFetch,
    permits: &Arc<Semaphore>,
) -> Vec<JoinHandle<()>> {
    let sources = match engine.sources() {
        Ok(sources) => sources,
        Err(error) => {
            tracing::error!(%error, "reading sources to schedule failed");
            return Vec::new();
        }
    };
    let mut tasks = Vec::new();
    for source in sources
        .into_iter()
        .filter(|source| source.state == "active")
    {
        match engine.claim_source_occurrence(&source.id).await {
            Ok(Some(claim)) => {
                let engine = engine.clone();
                let source_id = source.id.clone();
                let fetch = Arc::clone(fetch);
                let permits = Arc::clone(permits);
                tasks.push(tokio::spawn(async move {
                    let Ok(_permit) = permits.acquire_owned().await else {
                        return;
                    };
                    let source_for_fetch = source_id.clone();
                    let occurrence = claim.occurrence.clone();
                    let run = run_source_once(
                        &engine,
                        &source_id,
                        Some((claim.generation, claim.version)),
                        move |url| fetch(&source_for_fetch, url),
                    )
                    .await;
                    let admitted = matches!(
                        &run,
                        Ok(SourceRun::Admitted { .. }) | Ok(SourceRun::Duplicate { .. })
                    );
                    match run {
                        Ok(SourceRun::Admitted { admission_id }) => tracing::info!(
                            source = %source_id,
                            occurrence = %occurrence,
                            admission_id,
                            "source event admitted"
                        ),
                        Ok(SourceRun::Duplicate { admission_id }) => tracing::info!(
                            source = %source_id,
                            occurrence = %occurrence,
                            admission_id,
                            "source event already admitted"
                        ),
                        Ok(SourceRun::Stopped) | Ok(SourceRun::Superseded) => {}
                        Ok(SourceRun::Unhealthy { reason }) => tracing::warn!(
                            source = %source_id,
                            occurrence = %occurrence,
                            %reason,
                            "source run unhealthy"
                        ),
                        Err(error) => tracing::error!(
                            source = %source_id,
                            occurrence = %occurrence,
                            %error,
                            "source run failed"
                        ),
                    }
                    if admitted && let Err(error) = engine.drive_source_runs(&source_id).await {
                        tracing::error!(source = %source_id, %error, "driving source runs failed");
                    }
                }));
            }
            Ok(None) => {}
            Err(error) => {
                tracing::error!(source = %source.id, %error, "claiming a source occurrence failed")
            }
        }
    }
    tasks
}

/// The schedule loop for active HTTP input sources, started by `serve` for as long as the host
/// serves.
pub(crate) async fn run_source_schedule(engine: Engine) {
    let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_SOURCE_RUNS));
    let fetch = production_fetch();
    loop {
        // Tasks are detached: dropping their handles lets a slow fetch never delay the next scan.
        drop(tick_sources(&engine, &fetch, &permits).await);
        tokio::time::sleep(SCAN_INTERVAL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source_fetch::{LoopbackHttp, fetch_once, serve_loopback};
    use assistant_api::web::RunQuery;
    use assistant_engine::cards::Surface;
    use assistant_engine::ports::clock::{Clock, Wait};
    use assistant_engine::ports::transform::TransformRunner;
    use assistant_engine::{CardAnswered, Engine, Proposal, SourceStop};
    use axum::Router;
    use axum::body::Body;
    use axum::extract::State;
    use axum::http::{StatusCode, header};
    use axum::response::Response as AxumResponse;
    use axum::routing::get;
    use serde_json::{Value, json};
    use std::future::pending;
    use std::net::SocketAddr;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant, SystemTime};
    use time::format_description::well_known::Rfc3339;

    struct TestClock {
        now: Mutex<SystemTime>,
    }

    impl TestClock {
        fn new(start: &str) -> Arc<Self> {
            Arc::new(Self {
                now: Mutex::new(instant(start)),
            })
        }

        fn set(&self, at: &str) {
            *self.now.lock().unwrap() = instant(at);
        }
    }

    impl Clock for TestClock {
        fn now(&self) -> SystemTime {
            *self.now.lock().unwrap()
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
        let parsed = time::OffsetDateTime::parse(text, &Rfc3339).unwrap();
        SystemTime::UNIX_EPOCH
            + Duration::from_secs(u64::try_from(parsed.unix_timestamp()).unwrap())
    }

    fn engine_at(path: &std::path::Path, clock: Arc<TestClock>) -> Engine {
        let engine = Engine::open_with_clock(path, clock).unwrap();
        engine.set_personas(["coordinator", "budget"]);
        let worker = crate::n1::test_worker();
        if let Err(reason) = worker.available() {
            panic!("the N1 worker is unavailable for the source schedule tests: {reason}");
        }
        engine.set_transform_runner(Arc::new(worker));
        engine
    }

    fn source_definition(id: &str, expression: &str) -> Value {
        json!({
            "lang": 1, "kind": "source", "id": id,
            "description": "Lit le flux des prix",
            "schedule": {"expression": expression, "timezone": "UTC"},
            "fetch": {"url": "https://example.test/feed"},
            "program": "source['body']['items'][0]",
            "event": {
                "payload": {
                    "type": "object",
                    "properties": {"id": {"type": "string"}, "amount": {"type": "integer"}},
                    "required": ["id", "amount"]
                },
                "id_field": "id"
            }
        })
    }

    async fn approve_source(engine: &Engine, document: &Value) {
        let Proposal::Proposed { card, .. } = engine
            .propose_source(serde_json::to_vec(document).unwrap())
            .await
            .unwrap()
        else {
            panic!("the source was refused");
        };
        let CardAnswered::Answered(_) = engine
            .answer_card(&card.id, &card.binding, "approve", Surface::Web)
            .await
            .unwrap()
        else {
            panic!("the source was not approved");
        };
    }

    async fn approve_reader(engine: &Engine, source_id: &str) {
        let workflow = json!({
            "lang": 1, "kind": "workflow", "id": format!("reader-{source_id}"), "persona": "budget",
            "mode": "parallel", "sensitivity": "private", "inputs": [],
            "subscribe": [{"event": format!("{source_id}@1")}],
            "limits": {"allowance_s": 60},
            "outputs": {"amount": {"type": "integer"}},
            "steps": [{"id": "read", "output": {"amount": "event.payload.amount"}}]
        });
        let Proposal::Proposed { card, .. } = engine
            .propose_workflow(serde_json::to_vec(&workflow).unwrap())
            .await
            .unwrap()
        else {
            panic!("the reader workflow was refused");
        };
        let CardAnswered::Answered(_) = engine
            .answer_card(&card.id, &card.binding, "approve", Surface::Web)
            .await
            .unwrap()
        else {
            panic!("the reader workflow was not approved");
        };
    }

    fn loopback_fetch(addr: SocketAddr) -> SourceFetch {
        Arc::new(move |_, url| {
            Box::pin(async move { fetch_once(&url, &LoopbackHttp { addr }).await })
        })
    }

    async fn tick(engine: &Engine, fetch: &SourceFetch, permits: &Arc<Semaphore>) -> usize {
        let tasks = tick_sources(engine, fetch, permits).await;
        let count = tasks.len();
        for task in tasks {
            task.await.unwrap();
        }
        count
    }

    async fn feed(State(counter): State<Arc<AtomicUsize>>) -> AxumResponse {
        let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
        let body = serde_json::to_vec(&json!({
            "items": [{"id": format!("a-{n}"), "amount": n as i64}]
        }))
        .unwrap();
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap()
    }

    // Given a source scheduled every five minutes, and a home restored after three occurrences
    // When its first start is settled and the schedule loop ticks
    // Then the missed occurrences fetch nothing, and the next one is fetched
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_restored_home_does_not_fetch_the_occurrences_it_missed() {
        let clock = TestClock::new("2026-12-15T10:02:00Z");
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_at(&dir.path().join("engine.db"), clock.clone());
        approve_source(&engine, &source_definition("prices", "*/5 * * * *")).await;
        assert_eq!(
            engine
                .claim_source_occurrence("source.prices")
                .await
                .unwrap(),
            None
        );
        clock.set("2026-12-15T10:17:00Z");
        let home = assistant_engine::RestoredHome {
            id: "mark".into(),
            backup_ms: 0,
            position: assistant_engine::restored_position(engine.database_path()).unwrap(),
        };
        engine.settle_restored(home, vec![]).await.unwrap();
        assert_eq!(
            engine
                .claim_source_occurrence("source.prices")
                .await
                .unwrap(),
            None
        );
        clock.set("2026-12-15T10:20:00Z");
        let claimed = engine
            .claim_source_occurrence("source.prices")
            .await
            .unwrap();
        assert_eq!(claimed.unwrap().occurrence, "2026-12-15T10:20:00Z");
        engine.close();
    }

    // Given a source scheduled every five minutes and a loopback feed
    // When the schedule loop ticks at each occurrence, once with the engine reopened between
    // Then each occurrence is fetched and run once, and the reopened engine repeats nothing
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn each_occurrence_runs_once_and_a_restart_does_not_repeat_it() {
        let clock = TestClock::new("2026-12-15T10:02:00Z");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.db");
        let mut engine = engine_at(&path, clock.clone());
        approve_source(&engine, &source_definition("prices", "*/5 * * * *")).await;
        approve_reader(&engine, "source.prices").await;
        let counter = Arc::new(AtomicUsize::new(0));
        let addr = serve_loopback(
            Router::new()
                .route("/feed", get(feed))
                .with_state(counter.clone()),
        )
        .await;
        let fetch = loopback_fetch(addr);
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_SOURCE_RUNS));

        assert_eq!(tick(&engine, &fetch, &permits).await, 0);
        assert_eq!(counter.load(Ordering::SeqCst), 0);
        clock.set("2026-12-15T10:05:00Z");
        assert_eq!(tick(&engine, &fetch, &permits).await, 1);
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        assert_eq!(engine.runs(&RunQuery::default()).unwrap().items.len(), 1);
        assert_eq!(tick(&engine, &fetch, &permits).await, 0);
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        clock.set("2026-12-15T10:10:00Z");
        assert_eq!(tick(&engine, &fetch, &permits).await, 1);
        assert_eq!(counter.load(Ordering::SeqCst), 2);
        assert_eq!(engine.runs(&RunQuery::default()).unwrap().items.len(), 2);

        engine.close();
        engine = engine_at(&path, clock.clone());
        assert_eq!(tick(&engine, &fetch, &permits).await, 0);
        assert_eq!(counter.load(Ordering::SeqCst), 2);
        clock.set("2026-12-15T10:15:00Z");
        assert_eq!(tick(&engine, &fetch, &permits).await, 1);
        assert_eq!(counter.load(Ordering::SeqCst), 3);
        assert_eq!(engine.runs(&RunQuery::default()).unwrap().items.len(), 3);
    }

    // Given a source whose host was down across several occurrences
    // When the loop ticks once after coming back
    // Then the missed occurrences collapse into one fetch and run
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn missed_occurrences_collapse_into_one_run() {
        let clock = TestClock::new("2026-12-15T10:02:00Z");
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_at(&dir.path().join("engine.db"), clock.clone());
        approve_source(&engine, &source_definition("prices", "*/5 * * * *")).await;
        let counter = Arc::new(AtomicUsize::new(0));
        let addr = serve_loopback(
            Router::new()
                .route("/feed", get(feed))
                .with_state(counter.clone()),
        )
        .await;
        let fetch = loopback_fetch(addr);
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_SOURCE_RUNS));
        clock.set("2026-12-15T10:37:00Z");
        assert_eq!(tick(&engine, &fetch, &permits).await, 1);
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        assert_eq!(tick(&engine, &fetch, &permits).await, 0);
        assert_eq!(counter.load(Ordering::SeqCst), 1);
    }

    // Given three active sources due at the same occurrence
    // When the loop ticks and each fetch is slow
    // Then all three run and at most two fetches run at once
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slow_sources_run_in_parallel_with_at_most_two_at_once() {
        let clock = TestClock::new("2026-12-15T10:02:00Z");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.db");
        let engine = engine_at(&path, clock.clone());
        for id in ["one", "two", "three"] {
            approve_source(&engine, &source_definition(id, "*/5 * * * *")).await;
        }
        let counter = Arc::new(AtomicUsize::new(0));
        let addr = serve_loopback(
            Router::new()
                .route("/feed", get(feed))
                .with_state(counter.clone()),
        )
        .await;
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(AtomicUsize::new(0));
        let fetch: SourceFetch = {
            let active = Arc::clone(&active);
            let peak = Arc::clone(&peak);
            let started = Arc::clone(&started);
            Arc::new(move |_, url| {
                let active = Arc::clone(&active);
                let peak = Arc::clone(&peak);
                let started = Arc::clone(&started);
                Box::pin(async move {
                    let order = started.fetch_add(1, Ordering::SeqCst) + 1;
                    let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    // The first two fetches wait (up to 2 s) for each other, so parallelism is
                    // observed however slowly a loaded CI runner starts the second one; a fixed
                    // 40 ms sleep saw a peak of 1 there (2026-12-21). A serial loop still shows 1.
                    if order <= 2 {
                        for _ in 0..400 {
                            if active.load(Ordering::SeqCst) >= 2 {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                        peak.fetch_max(active.load(Ordering::SeqCst), Ordering::SeqCst);
                    }
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    let result = fetch_once(&url, &LoopbackHttp { addr }).await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    result
                })
            })
        };
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_SOURCE_RUNS));
        clock.set("2026-12-15T10:05:00Z");
        assert_eq!(tick(&engine, &fetch, &permits).await, 3);
        assert_eq!(counter.load(Ordering::SeqCst), 3);
        assert_eq!(peak.load(Ordering::SeqCst), 2);
    }

    // Given an approved source stopped by the owner at generation 1
    // When the next occurrence passes, the engine is reopened, and a new version is approved
    // Then no fetch runs while stopped, also after the restart, and the new approval runs again
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stopped_source_runs_again_only_after_a_new_approval() {
        let clock = TestClock::new("2026-12-15T10:02:00Z");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.db");
        let mut engine = engine_at(&path, clock.clone());
        let document = source_definition("prices", "*/5 * * * *");
        approve_source(&engine, &document).await;
        approve_reader(&engine, "source.prices").await;
        let counter = Arc::new(AtomicUsize::new(0));
        let addr = serve_loopback(
            Router::new()
                .route("/feed", get(feed))
                .with_state(counter.clone()),
        )
        .await;
        let fetch = loopback_fetch(addr);
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_SOURCE_RUNS));
        clock.set("2026-12-15T10:05:00Z");
        assert_eq!(tick(&engine, &fetch, &permits).await, 1);
        assert_eq!(counter.load(Ordering::SeqCst), 1);

        let SourceStop::Stopped(item) = engine.stop_source("source.prices", 1).await.unwrap()
        else {
            panic!("not stopped");
        };
        assert_eq!(item.state, "stopped");
        clock.set("2026-12-15T10:10:00Z");
        assert_eq!(tick(&engine, &fetch, &permits).await, 0);
        assert_eq!(counter.load(Ordering::SeqCst), 1);

        engine.close();
        engine = engine_at(&path, clock.clone());
        assert_eq!(tick(&engine, &fetch, &permits).await, 0);
        clock.set("2026-12-15T10:15:00Z");
        assert_eq!(tick(&engine, &fetch, &permits).await, 0);
        assert_eq!(counter.load(Ordering::SeqCst), 1);

        let mut second = document.clone();
        second["description"] = json!("Deuxième version");
        approve_source(&engine, &second).await;
        clock.set("2026-12-15T10:20:00Z");
        assert_eq!(tick(&engine, &fetch, &permits).await, 1);
        assert_eq!(counter.load(Ordering::SeqCst), 2);
    }

    // Given a claimed occurrence whose run is queued behind the concurrency limit
    // When the owner stops the source and approves a replacement version before the run starts
    // Then the queued run does nothing and the replacement source is never fetched
    #[tokio::test]
    async fn revoked_queue_entry_cannot_run_replacement() {
        let c = TestClock::new("2026-12-15T10:02:00Z");
        let dir = tempfile::tempdir().unwrap();
        let e = engine_at(&dir.path().join("e.db"), c.clone());
        approve_source(&e, &source_definition("prices", "*/5 * * * *")).await;
        let p = Arc::new(Semaphore::new(0));
        let n = Arc::new(AtomicUsize::new(0));
        let a = serve_loopback(
            Router::new()
                .route("/feed", get(feed))
                .with_state(n.clone()),
        )
        .await;
        c.set("2026-12-15T10:05:00Z");
        let jobs = tick_sources(&e, &loopback_fetch(a), &p).await;
        assert_eq!(jobs.len(), 1);
        assert!(matches!(
            e.stop_source("source.prices", 1).await.unwrap(),
            SourceStop::Stopped(_)
        ));
        approve_source(&e, &source_definition("prices", "0 23 * * *")).await;
        p.add_permits(1);
        for j in jobs {
            j.await.unwrap();
        }
        assert_eq!(n.load(Ordering::SeqCst), 0);
    }
}
