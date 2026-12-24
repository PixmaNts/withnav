//! Test cases for a workflow proposal: each case runs one synthetic event through the production
//! driver in a private in-memory store, with every external port answered from the case's
//! fixtures. A step with no fixture ends the case as `fixture_missing` before any port is
//! reached, so nothing outside the private store is ever called or sent; tool calls and effects
//! are recorded in the private store only.

use std::collections::BTreeMap;
use std::future::ready;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use assistant_api::web::{
    ExpectedTask, TestCase, TestCaseReport, TestEvent, TestMismatch, TestPartial, TestVerdict,
};
use assistant_core::definitions::blocks;
use assistant_core::n0::{schema, value};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::Permit;
use crate::cards::CardRules;
use crate::engine::EngineError;
use crate::ports::actuator::{ActuatorFuture, EffectClass, EffectOutcome};
use crate::ports::agents::{
    AgentFailure, AgentFuture, AgentRequest, BoundedAgentRequest, PersonaAgents,
};
use crate::ports::clock::{Clock, Wait};
use crate::ports::models::{
    CompleteRequest, DecideRequest, Decision, ModelCall, ModelError, ModelFuture, Models, Usage,
};
use crate::ports::tools::{
    PersonaTools, TextAnswer, ToolAnswer, ToolDescription, ToolFailure, ToolRequest,
};
use crate::ports::transform::{TransformReply, TransformRequest, TransformRunner};
use crate::store::Store;
use crate::store::claim::Limits;
use crate::store::effects::tool::ToolTarget;
use crate::store::simulation::{
    ProposalSnapshot, ReplayInput, ReplayInputSnapshot, ReplayRunSnapshot,
};
use crate::workers::drive::{self, CannedSteps, HostPorts, ReplayDriven};

/// The claim owner of a test-case run; private to the in-memory store.
const OWNER: &str = "test-case-driver";
/// The most step ids one case's report lists.
const MAX_STEPS_LISTED: usize = 40;
/// The longest `expected` or `got` text of a mismatch, in characters.
const MAX_TEXT: usize = 240;

/// Why the run was stopped before a step.
enum Stop {
    Missing(String),
    Invalid(String, &'static str),
    Unsupported(String),
}

/// What the hook and the canned ports share during one case.
#[derive(Default)]
struct Trace {
    current: String,
    steps: Vec<String>,
    truncated: bool,
    stop: Option<Stop>,
}

/// The canned ports of one case: every answer is a fixture of the step being run.
struct Canned {
    fixtures: BTreeMap<String, Value>,
    trace: Mutex<Trace>,
}

impl Canned {
    fn fixture(&self) -> Option<Value> {
        let trace = self.trace.lock().unwrap_or_else(|e| e.into_inner());
        self.fixtures.get(&trace.current).cloned()
    }
}

impl crate::ports::actuator::Actuator for Canned {
    type Request = ToolRequest;
    type Response = ToolAnswer;
    type Error = ToolFailure;

    fn effect_class(&self, _: &ToolRequest) -> EffectClass {
        EffectClass::NonIdempotent
    }

    fn perform(
        &self,
        _permit: Permit,
        _request: ToolRequest,
    ) -> ActuatorFuture<'_, ToolAnswer, ToolFailure> {
        let outcome = match self.fixture() {
            Some(structured) => EffectOutcome::Succeeded(ToolAnswer {
                structured: Some(structured),
                is_error: false,
            }),
            None => EffectOutcome::Failed(ToolFailure::Unavailable("no canned result".into())),
        };
        Box::pin(ready(outcome))
    }
}

impl PersonaTools for Canned {
    fn describe(&self, _: &str, _: &str, _: &str) -> Option<ToolDescription> {
        Some(ToolDescription::default())
    }

    fn perform_text(
        &self,
        _permit: Permit,
        _request: ToolRequest,
    ) -> ActuatorFuture<'_, TextAnswer, ToolFailure> {
        let outcome = match self.fixture() {
            Some(Value::String(text)) => EffectOutcome::Succeeded(TextAnswer {
                text: Some(text),
                cut: false,
                is_error: false,
            }),
            _ => EffectOutcome::Failed(ToolFailure::Unavailable("no canned text".into())),
        };
        Box::pin(ready(outcome))
    }
}

impl PersonaAgents for Canned {
    fn serves(&self, _: &str) -> bool {
        true
    }

    fn run(&self, _: AgentRequest) -> AgentFuture<'_> {
        let answer = match self.fixture() {
            Some(Value::String(text)) if !text.trim().is_empty() => Ok(text),
            Some(object @ Value::Object(_)) => Ok(object.to_string()),
            _ => Err(AgentFailure::Rejected("no usable canned answer")),
        };
        Box::pin(ready(answer))
    }

    fn run_bounded(&self, request: BoundedAgentRequest) -> AgentFuture<'_> {
        PersonaAgents::run(self, request.turn)
    }
}

impl Models for Canned {
    fn supports(&self, _: &str) -> bool {
        true
    }

    fn decide(&self, request: DecideRequest) -> ModelFuture<'_, Decision> {
        let result = match self.fixture() {
            Some(Value::String(answer)) if answer == "unsure" => Ok(Decision::Unsure),
            Some(Value::String(answer)) => request
                .answers
                .iter()
                .position(|offered| *offered == answer)
                .map(Decision::Answer)
                .ok_or(ModelError::InvalidResponse),
            _ => Err(ModelError::InvalidResponse),
        };
        Box::pin(ready(ModelCall {
            result,
            usage: Usage::default(),
            elapsed: Duration::ZERO,
        }))
    }

    fn complete(&self, _: CompleteRequest) -> ModelFuture<'_, Value> {
        Box::pin(ready(ModelCall {
            result: Err(ModelError::Unavailable),
            usage: Usage::default(),
            elapsed: Duration::ZERO,
        }))
    }
}

impl TransformRunner for Canned {
    fn available(&self) -> Result<(), String> {
        Ok(())
    }

    fn run(&self, _: TransformRequest) -> TransformReply {
        match self.fixture() {
            Some(result) => TransformReply::Result(result),
            None => TransformReply::Failed {
                code: crate::ports::transform::TransformError::Unavailable,
                message: "no canned result".into(),
            },
        }
    }
}

/// A private run's fixed clock at the case's event time.
struct CaseClock(SystemTime);

impl Clock for CaseClock {
    fn now(&self) -> SystemTime {
        self.0
    }

    fn wait_until(&self, _: SystemTime) -> Wait<'_> {
        Box::pin(ready(()))
    }

    fn monotonic_now(&self) -> Instant {
        Instant::now()
    }

    fn wait_until_monotonic(&self, _: Instant) -> Wait<'_> {
        Box::pin(ready(()))
    }
}

/// One private run is claimed at a time, whatever its source.
struct CaseWork;

impl Limits for CaseWork {
    fn parallel_limit(&self, _: &str) -> Option<u32> {
        Some(1)
    }

    fn claims_source(&self, _: Option<&str>) -> bool {
        true
    }
}

/// The step kinds the driver executes without leaving the private store.
fn is_deterministic(step: &Value) -> bool {
    ["output", "if", "task", "find_tasks", "seen", "loop"]
        .iter()
        .any(|kind| step.get(*kind).is_some())
}

/// Whether a fixture fits its step: the step it answers and the fixture, or why it does not.
type Shaped = fn(&Value, &Value) -> Result<(), &'static str>;

fn when(fits: bool, reason: &'static str) -> Result<(), &'static str> {
    if fits { Ok(()) } else { Err(reason) }
}

/// What a step reads from its fixture: `Ok(None)` when it reads none, `Ok(Some(shaped))` with
/// the check of what it accepts, `Err(())` for a step the simulation cannot run. A choice the
/// step does not offer is refused here, before the run: letting the driver meet it would end
/// the run as failed, which a test would read as a bug in the workflow instead of in the case.
fn fixture_need(step: &Value) -> Result<Option<Shaped>, ()> {
    if step.get("ask").is_some() {
        if step.pointer("/ask/choose").is_some() {
            // Whether the number is in the list is known once the list is computed.
            return Ok(Some(|_, fixture| {
                when(
                    fixture.is_null() || fixture.is_u64(),
                    "a list to choose from takes the number of an item, or null",
                )
            }));
        }
        Ok(Some(|step, fixture| {
            let Some(choice) = fixture.as_str() else {
                return when(
                    fixture.is_null(),
                    "the fixture has the wrong shape for this step",
                );
            };
            when(
                step["ask"]["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|offered| offered.as_str() == Some(choice)),
                "the option is not one the ask step offers",
            )
        }))
    } else if step.get("call").is_some() {
        Ok(Some(|_, fixture| {
            when(
                fixture.is_object(),
                "the fixture has the wrong shape for this step",
            )
        }))
    } else if step.pointer("/tool/text").is_some() {
        Ok(Some(|_, fixture| {
            when(
                fixture.is_string(),
                "the fixture is not the text this tool step declares",
            )
        }))
    } else if step.get("tool").is_some() || step.get("transform").is_some() {
        Ok(Some(|_, fixture| {
            when(
                !fixture.is_null(),
                "the fixture has the wrong shape for this step",
            )
        }))
    } else if step.get("agent").is_some() {
        Ok(Some(|_, fixture| {
            when(
                fixture.is_string() || fixture.is_object(),
                "the fixture has the wrong shape for this step",
            )
        }))
    } else if step.get("decide").is_some() {
        Ok(Some(|step, fixture| {
            let Some(answer) = fixture.as_str() else {
                return Err("the fixture has the wrong shape for this step");
            };
            when(
                answer == "unsure" || step["decide"]["answers"].get(answer).is_some(),
                "the answer is not one the decide step lists",
            )
        }))
    } else if is_deterministic(step) {
        Ok(None)
    } else {
        Err(())
    }
}

/// Fixtures keyed by an id no step of the workflow has: the typo that would otherwise read as a
/// missing fixture two steps later, or never.
fn unused_fixtures(steps: &Value, case: &TestCase) -> Vec<TestMismatch> {
    let known: Vec<&str> = blocks::all(steps)
        .into_iter()
        .filter_map(|step| step["id"].as_str())
        .collect();
    case.fixtures
        .keys()
        .filter(|key| !known.contains(&key.as_str()))
        .map(|key| TestMismatch {
            code: "unused_fixture".into(),
            path: format!("fixtures/{key}"),
            expected: Some("a step id of the workflow".into()),
            got: None,
        })
        .collect()
}

/// Whether two JSON values are the same, numbers by value: a run writes the integer `1` where
/// a case naturally says `1.0`, and neither is wrong.
fn same_value(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => match (a.as_i64(), b.as_i64()) {
            (Some(a), Some(b)) => a == b,
            _ => a.as_f64() == b.as_f64(),
        },
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_value(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, a)| b.get(key).is_some_and(|b| same_value(a, b)))
        }
        _ => left == right,
    }
}

/// The event a case runs on, checked against the proposal: which kind it is and whether its
/// payload fits the kind's (or the callable's) schema.
struct Planned {
    source: &'static str,
    kind: String,
    version: i64,
    payload: Value,
    occurred: String,
    /// `occurred` as milliseconds after 1970, which the simulated clock counts in.
    occurred_ms: u64,
}

fn plan(
    definition: &Value,
    snapshot: &ProposalSnapshot,
    event: &TestEvent,
    now_ms: i64,
) -> Result<Planned, String> {
    let subscribed: Vec<&str> = definition["subscribe"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["event"].as_str())
        .collect();
    let callable = definition.pointer("/callable/input");
    let call_kind = format!(
        "{}@{}",
        crate::store::calls::KIND,
        crate::store::calls::KIND_VERSION
    );
    let kind = match (&event.kind, subscribed.as_slice(), callable) {
        (Some(kind), _, _) => kind.clone(),
        (None, [only], None) => (*only).to_owned(),
        (None, [], Some(_)) => call_kind.clone(),
        _ => return Err("name the event kind (event.kind): the workflow has several".into()),
    };
    let is_call = kind == call_kind && callable.is_some();
    if !is_call && !subscribed.contains(&kind.as_str()) {
        return Err(format!("the workflow does not subscribe to {kind}"));
    }
    let (name, version) = kind
        .rsplit_once('@')
        .and_then(|(name, version)| Some((name, version.parse::<i64>().ok()?)))
        .ok_or_else(|| "event.kind is not kind@version".to_owned())?;
    let payload_schema = if is_call {
        callable.cloned()
    } else {
        snapshot
            .kind_definitions
            .iter()
            .find(|known| known.id == name && known.version == version)
            .and_then(|known| serde_json::from_str::<Value>(&known.definition).ok())
            .and_then(|known| known.get("payload").cloned())
    };
    if let Some(payload_schema) = payload_schema {
        let typed = schema::from_schema(&payload_schema)
            .map_err(|_| "the event payload schema is not usable".to_owned())?;
        let event_type = schema::Type::Object(BTreeMap::from([("payload".to_owned(), typed)]));
        value::Value::from_json(&json!({"payload": event.payload}), &event_type)
            .map_err(|_| "the event payload does not match the event's schema".to_owned())?;
    }
    let occurred = match &event.occurred {
        Some(text) => text.clone(),
        None => OffsetDateTime::from_unix_timestamp_nanos(i128::from(now_ms) * 1_000_000)
            .ok()
            .and_then(|at| at.format(&Rfc3339).ok())
            .ok_or_else(|| "the host clock is out of range".to_owned())?,
    };
    let at = assistant_core::input::event_time(&occurred)
        .ok_or_else(|| "event.occurred is not an RFC 3339 instant".to_owned())?;
    // The simulated clock counts from 1970: an earlier instant is a case the owner can fix, not
    // a host fault that should fail the whole batch.
    let occurred_ms = u64::try_from(at.unix_timestamp_nanos() / 1_000_000)
        .map_err(|_| "event.occurred is before 1970".to_owned())?;
    Ok(Planned {
        source: if is_call {
            crate::store::calls::SOURCE
        } else {
            crate::store::demo::DEMO_SOURCE
        },
        kind: name.to_owned(),
        version,
        payload: event.payload.clone(),
        occurred,
        occurred_ms,
    })
}

fn bound(text: String) -> String {
    if text.chars().count() <= MAX_TEXT {
        return text;
    }
    let mut cut: String = text.chars().take(MAX_TEXT).collect();
    cut.push('…');
    cut
}

fn mismatch(code: &str, path: String, expected: String, got: Option<String>) -> TestMismatch {
    TestMismatch {
        code: code.to_owned(),
        path,
        expected: Some(bound(expected)),
        got: got.map(bound),
    }
}

fn report(
    index: usize,
    case: &TestCase,
    verdict: TestVerdict,
    state: Option<String>,
    trace: Trace,
    mismatches: Vec<TestMismatch>,
    partial: Option<TestPartial>,
) -> TestCaseReport {
    TestCaseReport {
        index: u32::try_from(index).unwrap_or(u32::MAX),
        name: case.name.clone(),
        verdict,
        state,
        steps: trace.steps,
        steps_truncated: trace.truncated,
        mismatches,
        warnings: Vec::new(),
        partial,
    }
}

fn describe_task(title: &str, assignee: &str, category: &str) -> Value {
    json!({"title": title, "assignee": assignee, "category": category})
}

fn matches_task(
    expected: &ExpectedTask,
    got: &crate::store::simulation::ReplayCreatedTask,
) -> bool {
    expected.title == got.title
        && expected
            .assignee
            .as_deref()
            .is_none_or(|a| a == got.assignee)
        && expected
            .category
            .as_deref()
            .is_none_or(|c| c == got.category)
}

/// What the run left, compared with what the case expects.
fn check(
    case: &TestCase,
    run: &ReplayRunSnapshot,
    tasks: &[crate::store::simulation::ReplayCreatedTask],
) -> Vec<TestMismatch> {
    let mut found = Vec::new();
    let expected_state = case.expect.state.as_deref().unwrap_or("succeeded");
    if run.state != expected_state {
        let mut got = run.state.clone();
        if let Some(step) = run.next_node.as_ref().filter(|_| run.state != "succeeded") {
            got.push_str(&format!(" at step {step}"));
        }
        if let Some(cause) = &run.failure_cause {
            got.push_str(&format!(" ({cause})"));
        }
        found.push(mismatch(
            "state",
            "state".into(),
            expected_state.to_owned(),
            Some(got),
        ));
    }
    for (name, expected) in &case.expect.outputs {
        let got = run
            .outputs
            .iter()
            .rev()
            .find(|(written, _)| written == name)
            .and_then(|(_, text)| text.as_deref())
            .and_then(|text| serde_json::from_str::<Value>(text).ok());
        if !got.as_ref().is_some_and(|got| same_value(got, expected)) {
            found.push(mismatch(
                "output",
                format!("outputs/{name}"),
                expected.to_string(),
                got.map(|value| value.to_string()),
            ));
        }
    }
    if let Some(expected) = &case.expect.tasks
        && (expected.len() != tasks.len()
            || !expected
                .iter()
                .zip(tasks)
                .all(|(want, got)| matches_task(want, got)))
    {
        let got: Vec<Value> = tasks
            .iter()
            .map(|task| describe_task(&task.title, &task.assignee, &task.category))
            .collect();
        found.push(mismatch(
            "task",
            "tasks".into(),
            json!(expected).to_string(),
            Some(json!(got).to_string()),
        ));
    }
    found
}

/// Run every case of the request against the proposal, in order, each in its own private store.
pub(crate) async fn run_cases(
    snapshot: &ProposalSnapshot,
    cases: &[TestCase],
    now_ms: i64,
    rules: &CardRules,
) -> Result<Vec<TestCaseReport>, EngineError> {
    let candidate = &snapshot.candidate;
    let definition = &candidate.definition;
    let allowance_ms = definition["limits"]["allowance_s"]
        .as_i64()
        .and_then(|seconds| seconds.checked_mul(1_000))
        .filter(|millis| *millis > 0)
        .ok_or_else(|| EngineError::Store("the proposal has no allowance".into()))?;
    let tools = ToolTarget::all(definition);
    let mut reports = Vec::with_capacity(cases.len());
    for (index, case) in cases.iter().enumerate() {
        let planned = match plan(definition, snapshot, &case.event, now_ms) {
            Ok(planned) => planned,
            Err(reason) => {
                reports.push(report(
                    index,
                    case,
                    TestVerdict::Fail,
                    None,
                    Trace::default(),
                    vec![mismatch(
                        "event",
                        "event".into(),
                        "a valid event".into(),
                        Some(reason),
                    )],
                    None,
                ));
                continue;
            }
        };
        let clock = Arc::new(CaseClock(
            UNIX_EPOCH + Duration::from_millis(planned.occurred_ms),
        ));
        let seed = ReplayInputSnapshot {
            card_id: String::new(),
            binding: String::new(),
            workflow_id: candidate.workflow_id.clone(),
            base_version: 0,
            base_hash: String::new(),
            proposed_version: candidate.proposed_version,
            proposed_hash: candidate.proposed_hash.clone(),
            definition: definition.clone(),
            snapshot_ms: now_ms,
            inputs: vec![ReplayInput {
                admission_id: 1,
                admission_sequence: 1,
                source_id: planned.source.to_owned(),
                event_id: format!("test-case-{index}"),
                kind: planned.kind,
                kind_version: planned.version,
                occurred: planned.occurred,
                payload: planned.payload,
                content_hash: "test-case".into(),
            }],
            truncated: false,
            tasks: Vec::new(),
            waiting_keys: Vec::new(),
            seen_keys: Vec::new(),
            kind_definitions: snapshot.kind_definitions.clone(),
        };
        let store = Store::replay_private_store(&seed)?;
        store
            .grant_replay_tool_rights(
                candidate.workflow_id.clone(),
                candidate.proposed_version,
                tools.clone(),
            )
            .await?;
        let run_id = store
            .enqueue_replay_run(
                1,
                1,
                candidate.workflow_id.clone(),
                candidate.proposed_version,
                allowance_ms,
            )
            .await?;
        let claimed = store
            .claim_next(
                OWNER.into(),
                drive::LEASE_MS,
                clock.clone(),
                Arc::new(CaseWork),
            )
            .await
            .map_err(|error| EngineError::Store(format!("run: {error:?}")))?
            .ok_or_else(|| EngineError::Store("a test-case run was not claimable".into()))?;

        let canned = Arc::new(Canned {
            fixtures: case.fixtures.clone(),
            trace: Mutex::new(Trace::default()),
        });
        let steps = definition["steps"].clone();
        let hook = {
            let canned = Arc::clone(&canned);
            move |_run: &str, node: &str| {
                let mut trace = canned.trace.lock().unwrap_or_else(|e| e.into_inner());
                trace.current = node.to_owned();
                if trace.steps.len() < MAX_STEPS_LISTED {
                    trace.steps.push(node.to_owned());
                } else {
                    trace.truncated = true;
                }
                let Some(located) = blocks::locate(&steps, node) else {
                    return true;
                };
                let stop = match (fixture_need(located.step), canned.fixtures.get(node)) {
                    (Ok(None), _) => return true,
                    (Ok(Some(shaped)), Some(fixture)) => match shaped(located.step, fixture) {
                        Ok(()) => return true,
                        Err(reason) => Stop::Invalid(node.to_owned(), reason),
                    },
                    (Ok(Some(_)), None) => Stop::Missing(node.to_owned()),
                    (Err(()), _) => Stop::Unsupported(node.to_owned()),
                };
                trace.stop = Some(stop);
                false
            }
        };
        let ports = HostPorts {
            tools: Some(canned.clone()),
            agents: Some(canned.clone()),
            models: Some(canned.clone()),
            transforms: Some(canned.clone()),
            board_changed: None,
            canned: Some(Arc::new(CannedSteps {
                asks: case
                    .fixtures
                    .iter()
                    .filter(|(step, _)| is_step(definition, step, "ask"))
                    .map(|(step, answer)| {
                        let number = answer.as_u64().map(|number| number.to_string());
                        (step.clone(), answer.as_str().map(str::to_owned).or(number))
                    })
                    .collect(),
                calls: case
                    .fixtures
                    .iter()
                    .filter(|(step, _)| is_step(definition, step, "call"))
                    .map(|(step, outputs)| (step.clone(), outputs.clone()))
                    .collect(),
                stops_at_lists: false,
            })),
        };
        let driven = drive::simulated_drive(&store, claimed, clock, ports, rules, &hook).await?;
        drop(hook);
        let trace = std::mem::take(&mut *canned.trace.lock().unwrap_or_else(|e| e.into_inner()));
        let run = store
            .replay_run_snapshot(run_id)?
            .ok_or_else(|| EngineError::Store("a test-case run could not be read back".into()))?;
        reports.push(match driven {
            ReplayDriven::Finished
                if run.failure_cause.as_deref() == Some(crate::workers::choose::UNLISTED) =>
            {
                let step = run.next_node.clone().unwrap_or_default();
                let found = vec![mismatch(
                    "fixture_invalid",
                    format!("fixtures/{step}"),
                    "the number is not one of the items of the list".into(),
                    None,
                )];
                report(index, case, TestVerdict::Fail, None, trace, found, None)
            }
            ReplayDriven::Finished => {
                let tasks = store.replay_created_tasks()?;
                let mismatches = check(case, &run, &tasks);
                let verdict = if mismatches.is_empty() {
                    TestVerdict::Pass
                } else {
                    TestVerdict::Fail
                };
                report(
                    index,
                    case,
                    verdict,
                    Some(run.state.clone()),
                    trace,
                    mismatches,
                    None,
                )
            }
            ReplayDriven::Stopped => match trace.stop {
                Some(Stop::Missing(ref step)) => {
                    let found = vec![mismatch(
                        "fixture_missing",
                        format!("fixtures/{step}"),
                        "a canned result for this step".into(),
                        None,
                    )];
                    report(index, case, TestVerdict::Fail, None, trace, found, None)
                }
                Some(Stop::Invalid(ref step, reason)) => {
                    let found = vec![mismatch(
                        "fixture_invalid",
                        format!("fixtures/{step}"),
                        reason.into(),
                        None,
                    )];
                    report(index, case, TestVerdict::Fail, None, trace, found, None)
                }
                Some(Stop::Unsupported(ref step)) => {
                    let partial = TestPartial {
                        step: step.clone(),
                        reason: "unsupported_step".into(),
                    };
                    report(
                        index,
                        case,
                        TestVerdict::Partial,
                        None,
                        trace,
                        Vec::new(),
                        Some(partial),
                    )
                }
                None => {
                    return Err(EngineError::Store(
                        "a test-case run stopped for no reason".into(),
                    ));
                }
            },
            ReplayDriven::Lost => {
                return Err(EngineError::Store(
                    "a test-case run lost its private claim".into(),
                ));
            }
            ReplayDriven::Waited => {
                return Err(EngineError::Store(
                    "a test-case run parked on a private card".into(),
                ));
            }
        });
    }
    for (case, reported) in cases.iter().zip(reports.iter_mut()) {
        reported.warnings = unused_fixtures(&definition["steps"], case);
    }
    Ok(reports)
}

/// Whether `step` names a step of `kind` in `definition`.
fn is_step(definition: &Value, step: &str, kind: &str) -> bool {
    blocks::locate(&definition["steps"], step)
        .is_some_and(|located| located.step.get(kind).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given step kinds the driver runs in the private store, ones that read a fixture, and one it
    // has no executor for
    // When the need of each is read
    // Then only the second group names a shape, and the unknown step is refused as unsupported
    #[test]
    fn a_step_needs_a_fixture_only_when_it_leaves_the_private_store() {
        assert!(matches!(
            fixture_need(&json!({"id": "a", "output": {}})),
            Ok(None)
        ));
        let ask_step = json!({"id": "a", "ask": {"options": ["yes", "no"]}});
        let ask = fixture_need(&ask_step).unwrap().unwrap();
        assert!(ask(&ask_step, &json!("yes")).is_ok() && ask(&ask_step, &Value::Null).is_ok());
        assert!(ask(&ask_step, &json!("maybe")).is_err() && ask(&ask_step, &json!(3)).is_err());
        let decide_step = json!({"id": "a", "decide": {"answers": {"first": [], "unsure": []}}});
        let decide = fixture_need(&decide_step).unwrap().unwrap();
        assert!(decide(&decide_step, &json!("first")).is_ok());
        assert!(decide(&decide_step, &json!("unsure")).is_ok());
        assert!(decide(&decide_step, &json!("other")).is_err());
        assert!(decide(&decide_step, &json!({})).is_err());
        assert!(fixture_need(&json!({"id": "a", "wait": {}})).is_err());
    }

    // Given the integer 1 and the float 1.0, alone and inside arrays and objects
    // When they are compared
    // Then they are the same value, while 1 and 2 or a string "1" are not
    #[test]
    fn numbers_compare_by_value() {
        assert!(same_value(&json!(1), &json!(1.0)));
        assert!(same_value(
            &json!({"a": [1, 2.5]}),
            &json!({"a": [1.0, 2.5]})
        ));
        assert!(!same_value(&json!(1), &json!(2)));
        assert!(!same_value(&json!(1), &json!("1")));
        assert!(!same_value(&json!([1]), &json!([1, 1])));
    }
}
