//! Two demonstration workflows subscribed to one demonstration event kind, and the event that
//! runs both (product specification 4.6: "An event that matches several workflows runs all of
//! them, independently").
//!
//! Each workflow is one validated `output` step whose N0 expression reads only `now`, the
//! event's time, so the result is fixed by the event and never by the day the home was seeded.
//! The runs go through the store's real operations: admission creates one version-pinned run per
//! workflow, a claim fences each, the step's result and declared output commit with the next
//! position in one checkpoint, and `finish_run` ends it. Runs are driven here, one after the
//! other, while seeding; there is no background execution service yet.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use assistant_core::definitions::{self, validator};
use assistant_core::n0::{eval, syntax};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::admission::ParsedEvent;
use crate::engine::EngineError;
use crate::ports::clock::{Clock, Wait};
use crate::run::{ClaimToken, END_NODE, RunError};
use crate::store::{
    Store,
    checkpoint::NodeOutput,
    claim::{ClaimedRun, Limits, ReclaimOutcome},
    demo::{DemoWorkflow, StoredDefinition},
    runs::FinishOutcome,
};
use crate::workers::checkpoint::{self, CompletedNode};

/// The demonstration event kind both workflows subscribe to.
pub const KIND: &str = "demo.reading";
pub const KIND_VERSION: i64 = 1;

/// The ids of the demonstration workflows, in claim order.
pub const WORKFLOWS: [&str; 2] = ["demo-releve-matin", "demo-releve-weekend"];

/// The demonstration event: a meter reading taken on Monday 2026-12-07 at 09:30 in Paris.
const EVENT: &str = r#"{"id":"demo-reading-2026-12-07","kind":"demo.reading@1","occurred":"2026-12-07T08:30:00Z","payload":{"demo":true,"meter":"compteur EDF","kwh":4213}}"#;

/// Who claims the runs, and for how long a claim holds without renewal.
const OWNER: &str = "demo-seed";
const LEASE_MS: i64 = 60_000;
const COORDINATOR: &str = "coordinator";

/// Called with a run id after its last checkpoint and before `finish_run` (crash tests).
pub(crate) type BeforeFinish = dyn Fn(&str) + Send + Sync;

/// What seeding the workflows did.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Report {
    pub(crate) workflows_created: usize,
    pub(crate) events_admitted: usize,
    pub(crate) runs_finished: usize,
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

fn run_error(error: RunError) -> EngineError {
    store_error(format!("demonstration run: {error:?}"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Validate `value` as the engine would before any card, and return it as stored.
fn stored(value: &Value) -> Result<StoredDefinition, EngineError> {
    let bytes = serde_json::to_vec(value).map_err(store_error)?;
    let approved = format!("{KIND}@{KIND_VERSION}");
    let scope = definitions::scope::Scope::new();
    let context = validator::Context {
        reserved_ids: &["event"],
        approved_kinds: &[&approved],
        priced_models: &[],
        declared_tools: &[],
        authorized_tools: &[],
        known_inputs: &[],
        initial_scope: &scope,
        other_workflows: &[],
        supported_kinds: &["output"],
    };
    let id = value["id"].as_str().unwrap_or_default().to_owned();
    let diagnostics = validator::validate(&bytes, &context);
    if let Some(first) = diagnostics.first() {
        return Err(store_error(format!(
            "demonstration workflow {id} is invalid: {} at {}",
            first.code, first.path
        )));
    }
    let (_, canonical) = definitions::parse(&bytes)
        .map_err(|_| store_error("demonstration workflow has no canonical form"))?;
    Ok(StoredDefinition {
        id,
        hash: hex(&canonical.sha256),
        text: String::from_utf8(canonical.bytes).map_err(store_error)?,
    })
}

fn kind_definition() -> Result<StoredDefinition, EngineError> {
    let value =
        json!({"lang": 1, "kind": "event_kind", "id": KIND, "version": KIND_VERSION, "demo": true});
    let canonical = assistant_core::canonical::encode(&value).map_err(store_error)?;
    Ok(StoredDefinition {
        id: KIND.into(),
        hash: hex(&canonical.sha256),
        text: String::from_utf8(canonical.bytes).map_err(store_error)?,
    })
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

/// One run at a time of each seeded demonstration workflow, and no run of any other: a demo
/// home may hold other workflows, whose runs are not this driver's to execute.
struct OneAtATime(Vec<String>);

impl Limits for OneAtATime {
    fn parallel_limit(&self, _: &str) -> Option<u32> {
        Some(1)
    }
    fn claims(&self, workflow_id: &str) -> bool {
        self.0.iter().any(|seeded| seeded == workflow_id)
    }
}

/// Expired claims looked at per seeding; demonstration runs are a handful.
const EXPIRED_BATCH: u32 = 64;

/// Install `values`, admit the demonstration event, and drive every queued run to its end.
pub(crate) async fn seed(
    store: &Store,
    values: Vec<Value>,
    now: SystemTime,
    before_finish: Option<&BeforeFinish>,
) -> Result<Report, EngineError> {
    let mut report = Report::default();
    let mut workflows = Vec::new();
    let mut entries = Vec::new();
    for value in &values {
        let definition = stored(value)?;
        let entry = value["steps"][0]["id"].as_str().unwrap_or_default();
        entries.push((definition.id.clone(), entry.to_owned()));
        workflows.push(DemoWorkflow {
            definition,
            kind: KIND.into(),
            kind_version: KIND_VERSION,
        });
    }
    report.workflows_created = store
        .install_demo_workflows(kind_definition()?, KIND_VERSION, workflows)
        .await?;
    let clock: Arc<dyn Clock> = Arc::new(SeedClock(now));
    let event = ParsedEvent::parse(EVENT.as_bytes())
        .map_err(|_| store_error("the demonstration event does not parse"))?;
    match store.admit_demo_event(event, clock.clone()).await? {
        assistant_api::input::Admission::Admitted { .. } => report.events_admitted += 1,
        assistant_api::input::Admission::Duplicate { .. } => {}
        other => return Err(store_error(format!("demonstration event: {other:?}"))),
    }
    let seeded = Arc::new(OneAtATime(
        entries.iter().map(|(id, _)| id.clone()).collect(),
    ));
    store.bind_demo_entries(entries).await?;
    // A seeding stopped mid-run left its claim behind; once expired, the run is queued again.
    // Only demonstration runs: another workflow's expired claim belongs to its own recovery.
    for run_id in store
        .expired_runs(EXPIRED_BATCH, clock.clone())
        .await
        .map_err(run_error)?
    {
        let workflow = store.run_workflow(run_id.clone())?;
        if !workflow.is_some_and(|workflow| seeded.claims(&workflow)) {
            continue;
        }
        let outcome = store
            .reclaim_expired(
                run_id,
                OWNER.into(),
                LEASE_MS,
                clock.clone(),
                COORDINATOR.into(),
            )
            .await
            .map_err(run_error)?;
        if let ReclaimOutcome::Verify { .. } = outcome {
            return Err(store_error("a demonstration run has an effect to verify"));
        }
    }
    while let Some(claimed) = store
        .claim_next(OWNER.into(), LEASE_MS, clock.clone(), seeded.clone())
        .await
        .map_err(run_error)?
    {
        drive(store, claimed, clock.clone(), before_finish).await?;
        report.runs_finished += 1;
    }
    Ok(report)
}

/// Run a claimed run's remaining steps from its stored position, then finish it. A step that
/// fails ends its run as failed; the caller goes on with the next run.
async fn drive(
    store: &Store,
    claimed: ClaimedRun,
    clock: Arc<dyn Clock>,
    before_finish: Option<&BeforeFinish>,
) -> Result<(), EngineError> {
    let token = claimed.token;
    let mut run = checkpoint::resume(store, &token, claimed.expires_at, clock.clone())
        .await
        .map_err(run_error)?;
    let context = store
        .step_context(token.run_id().to_owned())?
        .ok_or_else(|| store_error("a demonstration run has no pinned definition or event"))?;
    let definition: Value = serde_json::from_str(&context.definition).map_err(store_error)?;
    let occurred = OffsetDateTime::parse(&context.occurred, &Rfc3339).map_err(store_error)?;
    let triggering_time = i64::try_from(occurred.unix_timestamp_nanos() / 1_000_000)
        .map_err(|_| store_error("the event time is out of range"))?;
    let steps = definition["steps"].as_array().cloned().unwrap_or_default();
    loop {
        let position = run
            .position()
            .cloned()
            .ok_or_else(|| run_error(RunError::InvalidTransition))?;
        if position.next_node == END_NODE {
            break;
        }
        let Some(index) = steps.iter().position(|s| s["id"] == position.next_node) else {
            return finish(store, &token, FinishOutcome::Failed, &position, clock, None).await;
        };
        let started = clock.monotonic_now();
        let Some(outputs) = outputs(&steps[index], occurred, triggering_time) else {
            return finish(store, &token, FinishOutcome::Failed, &position, clock, None).await;
        };
        let result = Value::Object(
            outputs
                .iter()
                .map(|o| {
                    let value = serde_json::from_str(&o.value).unwrap_or(Value::Null);
                    (o.name.clone(), value)
                })
                .collect(),
        );
        let next_node = steps
            .get(index + 1)
            .and_then(|s| s["id"].as_str())
            .unwrap_or(END_NODE)
            .to_owned();
        checkpoint::checkpoint(
            store,
            &mut run,
            &token,
            CompletedNode {
                node_id: position.next_node.clone(),
                result: result.to_string(),
                next_node,
                next_iteration: u64::try_from(position.iteration).unwrap_or_default(),
                outputs,
            },
            started,
            clock.clone(),
        )
        .await
        .map_err(run_error)?;
    }
    let position = run
        .position()
        .cloned()
        .ok_or_else(|| run_error(RunError::InvalidTransition))?;
    finish(
        store,
        &token,
        FinishOutcome::Succeeded,
        &position,
        clock,
        before_finish,
    )
    .await
}

async fn finish(
    store: &Store,
    token: &ClaimToken,
    outcome: FinishOutcome,
    position: &crate::run::RunPosition,
    clock: Arc<dyn Clock>,
    before_finish: Option<&BeforeFinish>,
) -> Result<(), EngineError> {
    if let Some(hook) = before_finish {
        hook(token.run_id());
    }
    store
        .finish_run(
            token.clone(),
            outcome,
            position.next_node.clone(),
            position.iteration,
            COORDINATOR.into(),
            clock,
        )
        .await
        .map_err(run_error)
}

/// The declared outputs an `output` step writes, each N0 expression evaluated with `now` set to
/// the event time; `None` when a step is not an output step or an expression fails.
fn outputs(step: &Value, now: OffsetDateTime, triggering_time: i64) -> Option<Vec<NodeOutput>> {
    let writes = step.get("output")?.as_object()?;
    let limits = syntax::Limits::default();
    let env = eval::Env::new(BTreeMap::new(), now);
    writes
        .iter()
        .map(|(name, expression)| {
            let expr = syntax::parse(expression.as_str()?, &limits).ok()?;
            let value = eval::evaluate(&expr, &env, &eval::Limits::default()).ok()?;
            Some(NodeOutput {
                name: name.clone(),
                value: value.to_json().ok()?.to_string(),
                triggering_time,
            })
        })
        .collect()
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
