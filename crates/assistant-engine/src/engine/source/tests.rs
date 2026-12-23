use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};
use time::format_description::well_known::Rfc3339;

use super::*;
use crate::cards::Surface;
use crate::test_support::clock::ControlledClock;
use crate::{CardAnswered, Proposal, SourceStop};

fn instant(text: &str) -> SystemTime {
    let parsed = time::OffsetDateTime::parse(text, &Rfc3339).unwrap();
    SystemTime::UNIX_EPOCH + Duration::from_secs(u64::try_from(parsed.unix_timestamp()).unwrap())
}

fn source_definition(id: &str, expression: &str) -> Value {
    json!({
        "lang": 1, "kind": "source", "id": id,
        "description": "Lit le flux des prix",
        "schedule": {"expression": expression, "timezone": "UTC"},
        "fetch": {"url": "https://example.org/feed.json"},
        "program": "source['body']",
        "event": {
            "payload": {
                "type": "object",
                "properties": {"id": {"type": "string"}},
                "required": ["id"]
            },
            "id_field": "id"
        }
    })
}

struct Home {
    _dir: tempfile::TempDir,
    path: PathBuf,
    engine: Engine,
    clock: ControlledClock,
}

impl Home {
    fn new(start: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.db");
        let clock = ControlledClock::new(instant(start));
        let engine = Engine::open_with_clock(&path, Arc::new(clock.clone())).unwrap();
        engine.set_personas(["coordinator", "budget"]);
        Self {
            _dir: dir,
            path,
            engine,
            clock,
        }
    }

    fn reopen(self) -> Self {
        let Home {
            _dir,
            path,
            engine,
            clock,
        } = self;
        engine.close();
        let engine = Engine::open_with_clock(&path, Arc::new(clock.clone())).unwrap();
        engine.set_personas(["coordinator", "budget"]);
        Self {
            _dir,
            path,
            engine,
            clock,
        }
    }

    async fn approve(&self, document: &Value) {
        let Proposal::Proposed { card, .. } = self
            .engine
            .propose_source(serde_json::to_vec(document).unwrap())
            .await
            .unwrap()
        else {
            panic!("the source was refused");
        };
        let CardAnswered::Answered(_) = self
            .engine
            .answer_card(&card.id, &card.binding, "approve", Surface::Web)
            .await
            .unwrap()
        else {
            panic!("the source was not approved");
        };
    }

    async fn claim(&self, at: &str) -> Option<String> {
        self.clock.set_wall(instant(at));
        self.engine
            .claim_source_occurrence("source.prices")
            .await
            .unwrap()
            .map(|claim| claim.occurrence)
    }
}

// Given a source scheduled every five minutes at 10:02
// When the clock advances through 10:05, 10:10 and 10:15, once with the engine reopened between
// When the host stays down for several occurrences and comes back
// Then each occurrence is claimed once, reopening claims nothing twice, and the missed
//   occurrences collapse into the single newest one
#[tokio::test]
async fn source_occurrences_are_claimed_once_and_missed_ones_collapse() {
    let home = Home::new("2026-12-15T10:02:00Z");
    home.approve(&source_definition("prices", "*/5 * * * *"))
        .await;

    assert_eq!(home.claim("2026-12-15T10:02:00Z").await, None);
    assert_eq!(home.claim("2026-12-15T10:04:59Z").await, None);
    assert_eq!(
        home.claim("2026-12-15T10:05:00Z").await.as_deref(),
        Some("2026-12-15T10:05:00Z")
    );
    assert_eq!(home.claim("2026-12-15T10:05:00Z").await, None);
    assert_eq!(
        home.claim("2026-12-15T10:10:00Z").await.as_deref(),
        Some("2026-12-15T10:10:00Z")
    );

    let home = home.reopen();
    assert_eq!(home.claim("2026-12-15T10:10:00Z").await, None);
    assert_eq!(
        home.claim("2026-12-15T10:15:00Z").await.as_deref(),
        Some("2026-12-15T10:15:00Z")
    );

    let home = home.reopen();
    assert_eq!(
        home.claim("2026-12-15T10:37:00Z").await.as_deref(),
        Some("2026-12-15T10:35:00Z")
    );
    assert_eq!(home.claim("2026-12-15T10:37:00Z").await, None);
    assert_eq!(
        home.claim("2026-12-15T10:40:00Z").await.as_deref(),
        Some("2026-12-15T10:40:00Z")
    );
}

// Given a source stopped at its generation, then reopened, then approved again as a new version
// When occurrences reach the schedule
// Then a stopped source claims nothing, also across a restart and a stale stop is refused, and a
//   new approval makes it run again
#[tokio::test]
async fn a_stopped_source_claims_nothing_until_a_new_approval() {
    let home = Home::new("2026-12-15T10:02:00Z");
    let document = source_definition("prices", "*/5 * * * *");
    home.approve(&document).await;
    assert_eq!(
        home.claim("2026-12-15T10:05:00Z").await.as_deref(),
        Some("2026-12-15T10:05:00Z")
    );

    let SourceStop::Stopped(item) = home.engine.stop_source("source.prices", 1).await.unwrap()
    else {
        panic!("not stopped");
    };
    assert_eq!(item.state, "stopped");
    assert_eq!(home.claim("2026-12-15T10:10:00Z").await, None);

    let home = home.reopen();
    assert_eq!(home.claim("2026-12-15T10:15:00Z").await, None);
    let SourceStop::Stopped(_) = home.engine.stop_source("source.prices", 1).await.unwrap() else {
        panic!("already stopped");
    };
    let SourceStop::GenerationChanged(item) =
        home.engine.stop_source("source.prices", 0).await.unwrap()
    else {
        panic!("stale stop accepted");
    };
    assert_eq!(item.state, "stopped");

    let mut second = document.clone();
    second["description"] = json!("Deuxième version");
    home.approve(&second).await;
    assert_eq!(home.claim("2026-12-15T10:15:00Z").await, None);
    assert_eq!(
        home.claim("2026-12-15T10:20:00Z").await.as_deref(),
        Some("2026-12-15T10:20:00Z")
    );
}

// Given a source release 0.12.0 left failing, which kept only its last failure
// When it fails twice more under this release, the engine reopened between
// Then the failure from before the update counts, and is when the outage began
#[tokio::test]
async fn a_source_already_failing_at_the_update_counts_that_failure() {
    let home = Home::new("2026-12-23T10:00:00Z");
    home.approve(&source_definition("prices", "*/5 * * * *"))
        .await;
    let fail = async |home: &Home| {
        home.engine
            .record_source_unhealthy("source.prices", 1, "fetch:timeout")
            .await
            .unwrap();
    };
    fail(&home).await;
    home.engine
        .store
        .execute_batch_for_test("DELETE FROM kv_entry WHERE owner_kind='source.failing'".into())
        .await;
    home.clock.advance(std::time::Duration::from_secs(300));
    fail(&home).await;
    assert_eq!(home.engine.outages().unwrap().sources, []);
    let home = home.reopen();
    fail(&home).await;
    let outages = home.engine.outages().unwrap().sources;
    assert_eq!(outages.len(), 1);
    assert_eq!(outages[0].since.as_deref(), Some("2026-12-23T10:00:00Z"));
}
