//! Two demonstration workflows subscribed to one demonstration event kind, and the event that
//! runs both (product specification 4.6: "An event that matches several workflows runs all of
//! them, independently").
//!
//! Each workflow is one validated `output` step whose N0 expression reads only `now`, the
//! event's time, so the result is fixed by the event and never by the day the home was seeded.
//! Admission creates one version-pinned run per workflow; seeding then drains the queued runs
//! through the engine's driver (`workers::drive`), as `assistant serve` does at start.

use std::sync::Arc;
use std::time::{Instant, SystemTime};

use assistant_core::definitions::{self, validator};
use serde_json::{Value, json};

use crate::admission::ParsedEvent;
use crate::cards::CardRules;
use crate::engine::EngineError;
use crate::ports::clock::{Clock, Wait};
use crate::store::{
    Store,
    demo::{DemoCatalogue, DemoWorkflow, StoredDefinition},
};
use crate::workers::drive;

/// The demonstration event kind both workflows subscribe to.
pub const KIND: &str = "demo.reading";
pub const KIND_VERSION: i64 = 1;

/// The ids of the demonstration workflows, in claim order.
pub const WORKFLOWS: [&str; 2] = ["demo-releve-matin", "demo-releve-weekend"];

/// The demonstration event: a meter reading taken on Monday 2026-12-07 at 09:30 in Paris.
const EVENT: &str = r#"{"id":"demo-reading-2026-12-07","kind":"demo.reading@1","occurred":"2026-12-07T08:30:00Z","payload":{"demo":true,"meter":"compteur EDF","kwh":4213}}"#;

pub(crate) use crate::workers::drive::BeforeFinish;

/// What seeding the workflows did.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Report {
    pub(crate) workflows_created: usize,
    pub(crate) events_admitted: usize,
    pub(crate) runs_finished: u64,
}

fn workflow(id: &str, step: &str, output: &str, expression: &str) -> Value {
    json!({
        "lang": 1,
        "kind": "workflow",
        "id": id,
        "persona": "budget",
        "mode": "parallel",
        "sensitivity": "private",
        "inputs": [],
        "subscribe": [{"event": format!("{KIND}@{KIND_VERSION}")}],
        "limits": {"allowance_s": 60},
        "outputs": {output: {"type": "boolean"}},
        "steps": [{"id": step, "output": {output: expression}}]
    })
}

/// The demonstration workflow definitions, in [`WORKFLOWS`] order.
pub(crate) fn definitions() -> Vec<Value> {
    vec![
        workflow(
            WORKFLOWS[0],
            "morning_check",
            "morning",
            "dates.hour(now) < 12",
        ),
        workflow(
            WORKFLOWS[1],
            "weekend_check",
            "weekend",
            "dates.weekday(now) >= 5",
        ),
    ]
}

fn store_error(reason: impl std::fmt::Display) -> EngineError {
    EngineError::Store(reason.to_string())
}

/// Validate `value` as the engine would before any card, and return it as stored.
fn stored(value: &Value) -> Result<StoredDefinition, EngineError> {
    let bytes = serde_json::to_vec(value).map_err(store_error)?;
    let approved = format!("{KIND}@{KIND_VERSION}");
    let context = validator::Context {
        reserved_ids: &["event"],
        approved_kinds: &[&approved],
        priced_models: &[],
        declared_tools: &[],
        authorized_tools: &[],
        known_inputs: &[],
        event_schemas: &[],
        other_workflows: &[],
        supported_kinds: &["output"],
        tools: &[],
    };
    let id = value["id"].as_str().unwrap_or_default().to_owned();
    let diagnostics = validator::validate(&bytes, &context);
    if let Some(first) = diagnostics.first() {
        return Err(store_error(format!(
            "demonstration workflow {id} is invalid: {} at {}",
            first.code, first.path
        )));
    }
    let (parsed, _) = definitions::parse(&bytes)
        .map_err(|_| store_error("demonstration workflow has no canonical form"))?;
    StoredDefinition::of(&id, &parsed).map_err(store_error)
}

fn kind_definition() -> Result<StoredDefinition, EngineError> {
    let value =
        json!({"lang": 1, "kind": "event_kind", "id": KIND, "version": KIND_VERSION, "demo": true});
    StoredDefinition::of(KIND, &value).map_err(store_error)
}

/// Wall time fixed at the seeding instant, so a claim taken while seeding never expires under
/// it; elapsed time is real. Nothing waits while seeding: a wait completes only when already due.
struct SeedClock(SystemTime);

fn due(due: bool) -> Wait<'static> {
    if due {
        Box::pin(std::future::ready(()))
    } else {
        Box::pin(std::future::pending())
    }
}

impl Clock for SeedClock {
    fn now(&self) -> SystemTime {
        self.0
    }
    fn wait_until(&self, deadline: SystemTime) -> Wait<'_> {
        due(deadline <= self.0)
    }
    fn monotonic_now(&self) -> Instant {
        Instant::now()
    }
    fn wait_until_monotonic(&self, deadline: Instant) -> Wait<'_> {
        due(deadline <= Instant::now())
    }
}

/// Install the demonstration kinds, personas and `values`, admit the demonstration event, and
/// drain every queued demonstration run.
pub(crate) async fn seed(
    store: &Store,
    values: Vec<Value>,
    now: SystemTime,
    before_finish: Option<&BeforeFinish>,
) -> Result<Report, EngineError> {
    let mut report = Report::default();
    let mut workflows = Vec::new();
    for value in &values {
        workflows.push(DemoWorkflow {
            definition: stored(value)?,
            persona: value["persona"].as_str().unwrap_or_default().to_owned(),
            kind: KIND.into(),
            kind_version: KIND_VERSION,
        });
    }
    let catalogue = DemoCatalogue {
        kinds: vec![
            (kind_definition()?, KIND_VERSION),
            (
                super::invoices::kind_definition().map_err(store_error)?,
                super::invoices::KIND_VERSION,
            ),
        ],
        workflows,
    };
    report.workflows_created = store.install_demo(catalogue).await?;
    let clock: Arc<dyn Clock> = Arc::new(SeedClock(now));
    let event = ParsedEvent::parse(EVENT.as_bytes())
        .map_err(|_| store_error("the demonstration event does not parse"))?;
    match store.admit_demo_event(event, clock.clone()).await? {
        assistant_api::input::Admission::Admitted { .. } => report.events_admitted += 1,
        assistant_api::input::Admission::Duplicate { .. } => {}
        other => return Err(store_error(format!("demonstration event: {other:?}"))),
    }
    report.runs_finished = drive::drain(
        store,
        clock,
        Default::default(),
        &drive::EVENT_SOURCES,
        &CardRules {
            quiet: assistant_core::time::quiet::DEFAULT,
            zone: Arc::new(assistant_core::time::zone::PARIS),
        },
        before_finish,
        None,
    )
    .await?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::demo::runs;
    use std::time::{Duration, UNIX_EPOCH};

    /// 2026-12-09 10:00 in Paris, two days after the demonstration event.
    fn morning() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_796_806_800)
    }

    /// 2026-12-07T08:30:00Z, when the demonstration reading was taken.
    const OCCURRED_MS: i64 = 1_796_632_200_000;

    async fn seed_into(path: &std::path::Path, values: Vec<Value>) -> Report {
        let store = Store::open(path).unwrap();
        let report = seed(&store, values, morning(), None).await.unwrap();
        store.close();
        report
    }

    #[tokio::test]
    async fn one_event_runs_both_workflows_once_each_at_their_pinned_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.db");
        let report = seed_into(&path, definitions()).await;
        assert_eq!(
            report,
            Report {
                workflows_created: 2,
                events_admitted: 1,
                runs_finished: 2
            }
        );
        let first = runs(&path);
        assert_eq!(seed_into(&path, definitions()).await, Report::default());
        assert_eq!(runs(&path), first);
        let expected = [
            (WORKFLOWS[0], "morning_check", "morning", "true"),
            (WORKFLOWS[1], "weekend_check", "weekend", "false"),
        ];
        assert_eq!(first.len(), 2);
        // Only the seeded workflows' persona is recorded; any other comes with its activation.
        let store = Store::open(&path).unwrap();
        let personas = store.text_for_test("SELECT group_concat(id) FROM persona");
        store.close();
        assert_eq!(personas.as_deref(), Some("budget"));
        for (run, (workflow, step, output, value)) in first.iter().zip(expected) {
            assert_eq!(run.run_id, format!("event:1:{workflow}"));
            assert_eq!(run.workflow_id, workflow);
            assert_eq!(run.state, "succeeded");
            assert_eq!(run.event_admission_id, Some(1));
            assert!(run.pinned_active);
            assert_eq!(run.failure_streak, 0);
            assert!(!run.claimed);
            assert_eq!(
                run.node_results,
                [(step.to_owned(), 0, format!(r#"{{"{output}":{value}}}"#))]
            );
            assert_eq!(
                run.outputs,
                [(output.to_owned(), value.to_owned(), OCCURRED_MS)]
            );
        }
    }

    #[tokio::test]
    async fn a_failing_workflow_does_not_block_its_sibling() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.db");
        // Checks as a boolean, then divides by zero when it runs; claimed first by id order.
        let failing = workflow("demo-a-fails", "divide", "ok", "1 // 0 == 0");
        let report = seed_into(&path, vec![failing, definitions().remove(1)]).await;
        assert_eq!(report.runs_finished, 2);
        let [failed, sibling] = <[_; 2]>::try_from(runs(&path)).unwrap();
        assert_eq!(failed.workflow_id, "demo-a-fails");
        assert_eq!(failed.state, "failed");
        assert_eq!(failed.failure_streak, 1);
        assert!(failed.node_results.is_empty() && failed.outputs.is_empty());
        assert_eq!(sibling.workflow_id, WORKFLOWS[1]);
        assert_eq!(sibling.state, "succeeded");
        assert_eq!(sibling.failure_streak, 0);
        assert_eq!(sibling.outputs.len(), 1);
    }

    #[tokio::test]
    async fn seeding_leaves_runs_of_other_workflows_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.db");
        let store = Store::open(&path).unwrap();
        // A queued workflow and a parallel one, each with a queued run, and one more run whose
        // claim expired long ago: none of them belongs to the demonstration.
        store
            .execute_batch_for_test(
                "INSERT INTO definition_version VALUES ('workflow','other-queued',1,'h','{}'),('workflow','other-parallel',1,'h','{}');
                     INSERT INTO workflow(id,mode,state,active_version) VALUES ('other-queued','queued','enabled',1),('other-parallel','parallel','enabled',1);
                     INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,next_node,remaining_allowance_ms)
                       VALUES ('other-queued-run','other-queued',1,'queued',1,'x',1000),('other-parallel-run','other-parallel',1,'queued',2,'x',1000);
                     INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,claim_owner,claim_generation,claim_expiry,next_node,remaining_allowance_ms)
                       VALUES ('other-expired-run','other-parallel',1,'running',3,'someone',4,1,'x',1000);"
                    .into(),
            )
            .await;
        let before: Vec<_> = runs(&path)
            .into_iter()
            .filter(|r| r.workflow_id.starts_with("other-"))
            .collect();
        let report = seed(&store, definitions(), morning(), None).await.unwrap();
        store.close();
        assert_eq!(report.runs_finished, 2);
        let after = runs(&path);
        let others: Vec<_> = after
            .iter()
            .filter(|r| r.workflow_id.starts_with("other-"))
            .cloned()
            .collect();
        assert_eq!(others, before);
        assert_eq!(
            others
                .iter()
                .map(|r| (r.run_id.as_str(), r.state.as_str(), r.claimed))
                .collect::<Vec<_>>(),
            [
                ("other-expired-run", "running", true),
                ("other-parallel-run", "queued", false),
                ("other-queued-run", "queued", false),
            ]
        );
        let reopened = Store::open(&path).unwrap();
        let owner =
            reopened.text_for_test("SELECT claim_owner FROM run WHERE id='other-expired-run'");
        reopened.close();
        assert_eq!(owner.as_deref(), Some("someone"));
        assert!(
            after
                .iter()
                .filter(|r| r.workflow_id.starts_with("demo-"))
                .all(|r| r.state == "succeeded")
        );
    }

    #[test]
    fn an_invalid_definition_is_refused_before_anything_is_installed() {
        let bad = workflow("demo-bad", "event", "ok", "42");
        let error = stored(&bad).err().unwrap().to_string();
        assert!(error.contains("demo-bad is invalid"), "{error}");
    }
}
