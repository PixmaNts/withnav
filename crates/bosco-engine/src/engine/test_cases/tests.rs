use crate::engine::test_cases::TestCasesOutcome;
use crate::ports::actuator::{Actuator, ActuatorFuture, EffectOutcome};
use crate::ports::agents::{AgentFailure, AgentFuture, AgentRequest, PersonaAgents};
use crate::ports::tools::{PersonaTools, ToolAnswer, ToolDescription, ToolFailure, ToolRequest};
use crate::test_support::clock::ControlledClock;
use crate::test_support::ports::{ScriptedModels, ScriptedTransforms};
use crate::{Engine, EngineError, Permit, Proposal};
use bosco_core::api::web::{Diagnostic, TestCase, TestCasesReport, TestVerdict};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 2026-12-09 10:00 in Paris (UTC+1).
fn morning() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_796_806_800)
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

struct Home {
    _dir: tempfile::TempDir,
    engine: Engine,
    rt: tokio::runtime::Runtime,
}

/// An engine with two approved event kinds, `demo.reading@1` and `demo.other@1`.
fn home() -> Home {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = Engine::open_with_clock(dir.path().join("engine.db"), Arc::new(clock)).unwrap();
    engine.set_personas(["bosco", "budget"]);
    let rt = runtime();
    rt.block_on(
        engine.store.execute_batch_for_test(
            "INSERT INTO source(id,kind) VALUES ('test','test');
         INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition) VALUES
           ('event_kind','demo.reading',1,'kind','{}'),
           ('event_kind','demo.other',1,'kind','{}');"
                .into(),
        ),
    );
    Home {
        _dir: dir,
        engine,
        rt,
    }
}

fn bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

/// A proposal as it was made.
struct Made {
    id: String,
}

impl Home {
    fn propose(&self, value: &Value) -> Proposal {
        self.rt
            .block_on(self.engine.propose_workflow(bytes(value)))
            .unwrap()
    }

    fn made(&self, proposal: Proposal) -> Made {
        match proposal {
            Proposal::Proposed { proposal, .. } => Made { id: proposal },
            Proposal::Invalid(errors) => panic!("refused: {errors:?}"),
        }
    }

    fn proposed(&self, value: &Value) -> Made {
        self.made(self.propose(value))
    }

    fn accept(&self, made: &Made) -> Result<(), Vec<Diagnostic>> {
        self.rt
            .block_on(self.engine.accept_definition(&made.id, Vec::new()))
            .unwrap()
    }

    fn refuse(&self, made: &Made) {
        self.rt
            .block_on(self.engine.settle_proposal(&made.id, "refused"))
            .unwrap();
    }

    fn activate(&self, value: &Value) {
        let made = self.proposed(value);
        self.accept(&made).unwrap();
    }

    fn install_note(&self) {
        self.rt.block_on(self.engine.install_owner_note()).unwrap();
    }

    fn count(&self, sql: &'static str) -> i64 {
        self.engine
            .store
            .text_for_test(sql)
            .unwrap()
            .parse()
            .unwrap()
    }
}

fn workflow_with(id: &str, subscribe: Value, outputs: Value, steps: Value) -> Value {
    json!({
        "lang": 1,
        "kind": "workflow",
        "id": id,
        "persona": "budget",
        "mode": "parallel",
        "sensitivity": "private",
        "inputs": [],
        "subscribe": subscribe,
        "limits": {"allowance_s": 60},
        "outputs": outputs,
        "steps": steps
    })
}

fn note_workflow(id: &str, outputs: Value, steps: Value) -> Value {
    workflow_with(id, json!([{"event": "owner.note@1"}]), outputs, steps)
}

/// A host tool that records any attempt to call it; a test run must not reach it.
#[derive(Default)]
struct CountingTools(AtomicUsize);

impl Actuator for CountingTools {
    type Request = ToolRequest;
    type Response = ToolAnswer;
    type Error = ToolFailure;

    fn perform(
        &self,
        _: Permit,
        request: ToolRequest,
    ) -> ActuatorFuture<'_, ToolAnswer, ToolFailure> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            let _ = request;
            EffectOutcome::Failed(ToolFailure::Unavailable("not called in replay".into()))
        })
    }
}

impl PersonaTools for CountingTools {
    fn describe(&self, persona: &str, server: &str, name: &str) -> Option<ToolDescription> {
        (persona == "budget" && server == "s" && name == "t")
            .then_some(ToolDescription { input_schema: None })
    }
}

/// A host persona that records any attempt to run a turn; a test run must not reach it.
#[derive(Default)]
struct CountingAgents(AtomicUsize);

impl PersonaAgents for CountingAgents {
    fn serves(&self, persona: &str) -> bool {
        persona == "budget"
    }

    fn run(&self, _: AgentRequest) -> AgentFuture<'_> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Err(AgentFailure::Unavailable) })
    }
}

/// The ports a candidate needs to pass proposal validation, with counters a test run must leave
/// at zero.
struct Ports {
    tools: Arc<CountingTools>,
    agents: Arc<CountingAgents>,
    models: Arc<ScriptedModels>,
}

fn ports(home: &Home) -> Ports {
    let tools = Arc::new(CountingTools::default());
    let agents = Arc::new(CountingAgents::default());
    let models = Arc::new(ScriptedModels::default());
    home.engine.set_tools(tools.clone());
    home.engine.set_agents(agents.clone());
    home.engine.set_models(models.clone());
    home.engine
        .set_transform_runner(Arc::new(ScriptedTransforms::default()));
    Ports {
        tools,
        agents,
        models,
    }
}

fn note_event(text: &str) -> Value {
    json!({"event": {"payload": {"reference": "R-1", "text": text}}})
}

/// A case on a note event, with `fixtures` by step id and `expect` as the request body gives it.
fn test_case(name: &str, fixtures: Value, expect: Value) -> TestCase {
    let mut case = note_event("bonjour");
    case["name"] = json!(name);
    case["fixtures"] = fixtures;
    case["expect"] = expect;
    serde_json::from_value(case).unwrap()
}

fn ran(outcome: TestCasesOutcome) -> TestCasesReport {
    match outcome {
        TestCasesOutcome::Ran(report) => *report,
        other => panic!("not run: {other:?}"),
    }
}

impl Home {
    fn test_cases(&self, proposal: &Made, cases: &[TestCase]) -> TestCasesReport {
        ran(self
            .rt
            .block_on(self.engine.test_proposal(&proposal.id, cases))
            .unwrap())
    }

    /// Rows a test run must leave as they were in the live store.
    fn live_counts(&self) -> Vec<i64> {
        [
            "SELECT CAST(COUNT(*) AS TEXT) FROM run",
            "SELECT CAST(COUNT(*) AS TEXT) FROM task",
            "SELECT CAST(COUNT(*) AS TEXT) FROM event",
            "SELECT CAST(COUNT(*) AS TEXT) FROM effect",
            "SELECT CAST(COUNT(*) AS TEXT) FROM output",
            "SELECT CAST(COUNT(*) AS TEXT) FROM run_question",
            "SELECT CAST(COUNT(*) AS TEXT) FROM grant_right",
        ]
        .into_iter()
        .map(|sql| self.count(sql))
        .collect()
    }
}

fn triage_workflow(id: &str) -> Value {
    note_workflow(
        id,
        json!({"urgent": {"type": "boolean"}}),
        json!([{"id": "triage", "decide": {
            "question": "Urgent ?",
            "answers": {
                "first": [{"id": "first_out", "output": {"urgent": "True"}}],
                "second": [{"id": "second_out", "output": {"urgent": "False"}}],
                "unsure": [{"id": "unsure_out", "output": {"urgent": "False"}}]
            }
        }}]),
    )
}

// Given a proposed workflow with a decision, and a model port that would count any call
// When one case per branch runs with canned decisions
// Then each branch passes with its output, the steps path names the branch taken, the model port
//   is never reached, and the live store is unchanged
#[test]
fn test_cases_pass_on_every_decision_branch_without_touching_the_live_store() {
    let home = home();
    home.install_note();
    let ports = ports(&home);
    let proposal = home.proposed(&triage_workflow("triage"));
    let before = home.live_counts();
    let report = home.test_cases(
        &proposal,
        &[
            test_case(
                "première",
                json!({"triage": "first"}),
                json!({"outputs": {"urgent": true}}),
            ),
            test_case(
                "seconde",
                json!({"triage": "second"}),
                json!({"outputs": {"urgent": false}}),
            ),
            test_case(
                "incertain",
                json!({"triage": "unsure"}),
                json!({"outputs": {"urgent": false}}),
            ),
        ],
    );
    assert_eq!((report.passed, report.failed, report.partial), (3, 0, 0));
    assert_eq!(report.cases[0].steps, ["triage", "first_out"]);
    assert_eq!(report.cases[1].steps, ["triage", "second_out"]);
    assert_eq!(report.cases[0].state.as_deref(), Some("succeeded"));
    assert_eq!(ports.models.counts(), (0, 0));
    assert_eq!(home.live_counts(), before);
    // The proposal carries the report.
    assert_eq!(
        home.engine
            .proposed_definition(&proposal.id)
            .unwrap()
            .unwrap()
            .change
            .test_report
            .unwrap()
            .passed,
        3
    );
}

// Given a workflow whose agent declares a result and a tool step with a declared result
// When the cases give canned answers
// Then the declared result and the canned tool content feed the next steps, and neither host
//   port is called nor any tool effect left behind
#[test]
fn test_cases_use_agent_and_tool_fixtures_downstream_and_dispatch_nothing() {
    let home = home();
    home.install_note();
    let ports = ports(&home);
    let proposal = home.proposed(&note_workflow(
        "chain",
        json!({"label": {"type": "string"}, "ok": {"type": "boolean"}}),
        json!([
            {"id": "classify", "agent": {
                "goal": "Classe la note.", "arguments": {"text": "event.payload.text"},
                "tools": [], "max_turns": 1, "max_output_tokens": 16, "timeout_s": 5,
                "result": {
                    "type": "object", "properties": {"label": {"type": "string"}},
                    "required": ["label"]
                }
            }},
            {"id": "call", "tool": {
                "server": "s", "name": "t", "arguments": {},
                "result": {"ok": {"type": "boolean"}}
            }},
            {"id": "out", "output": {"label": "classify.result.label", "ok": "call.ok"}}
        ]),
    ));
    let before = home.live_counts();
    let report = home.test_cases(
        &proposal,
        &[test_case(
            "chaîne",
            json!({"classify": {"label": "urgent"}, "call": {"ok": true}}),
            json!({"outputs": {"label": "urgent", "ok": true}}),
        )],
    );
    assert_eq!(report.cases[0].mismatches, []);
    assert_eq!(report.cases[0].verdict, TestVerdict::Pass);
    assert_eq!(report.cases[0].steps, ["classify", "call", "out"]);
    assert_eq!(ports.tools.0.load(Ordering::SeqCst), 0);
    assert_eq!(ports.agents.0.load(Ordering::SeqCst), 0);
    assert_eq!(home.live_counts(), before);
}

// Given a decision step and a case without a fixture for it, and a case whose expectation is wrong
// When they run
// Then the first fails as fixture_missing at that step, the second fails naming expected and got
#[test]
fn test_cases_report_a_missing_fixture_and_a_wrong_expectation() {
    let home = home();
    home.install_note();
    ports(&home);
    let proposal = home.proposed(&triage_workflow("triage"));
    let report = home.test_cases(
        &proposal,
        &[
            test_case("sans réponse", json!({}), json!({})),
            test_case(
                "à tort",
                json!({"triage": "first"}),
                json!({"outputs": {"urgent": false}}),
            ),
            test_case(
                "état",
                json!({"triage": "first"}),
                json!({"state": "failed"}),
            ),
        ],
    );
    assert_eq!((report.passed, report.failed), (0, 3));
    let missing = &report.cases[0];
    assert_eq!(missing.verdict, TestVerdict::Fail);
    assert_eq!(missing.mismatches[0].code, "fixture_missing");
    assert_eq!(missing.mismatches[0].path, "fixtures/triage");
    assert_eq!(missing.steps, ["triage"]);
    let wrong = &report.cases[1].mismatches[0];
    assert_eq!(
        (
            wrong.code.as_str(),
            wrong.path.as_str(),
            wrong.expected.as_deref(),
            wrong.got.as_deref()
        ),
        ("output", "outputs/urgent", Some("false"), Some("true"))
    );
    let state = &report.cases[2].mismatches[0];
    assert_eq!(
        (state.expected.as_deref(), state.got.as_deref()),
        (Some("failed"), Some("succeeded"))
    );
}

// Given an ask, a task creation and a called workflow
// When cases answer the ask with an option, with a refusal, and give the child's outputs
// Then each takes its arm, the created task is compared with title, assignee and category, and a
//   decision that is not offered or an invalid event is a failed case, never a run
#[test]
fn test_cases_cover_ask_call_tasks_and_invalid_events() {
    let home = home();
    home.install_note();
    ports(&home);
    home.activate(&json!({
        "lang": 1, "kind": "workflow", "id": "child", "persona": "budget", "mode": "parallel",
        "sensitivity": "private", "inputs": [], "subscribe": [], "limits": {"allowance_s": 60},
        "callable": {
            "description": "Renvoie un total.",
            "input": {"type": "object", "properties": {}},
            "allow": ["budget"]
        },
        "outputs": {"total": {"type": "integer"}},
        "steps": [{"id": "sum", "output": {"total": "1"}}]
    }));
    let proposal = home.proposed(&note_workflow(
        "parent",
        json!({"answer": {"type": "string"}, "total": {"type": "integer"}}),
        json!([
            {"id": "make", "task": {"create": {
                "assignee": "owner", "title": "event.payload.text", "category": "notes", "data": {}
            }}},
            {"id": "confirm", "ask": {
                "context": "event.payload.text",
                "options": ["yes", "no"],
                "on_answer": {
                    "yes": [{"id": "yes_out", "output": {"answer": "'yes'"}}],
                    "no": [{"id": "no_out", "output": {"answer": "'no'"}}]
                },
                "on_refused": [{"id": "refused_out", "output": {"answer": "'refused'"}}]
            }},
            {"id": "sub", "call": {"workflow": "child", "arguments": {}}},
            {"id": "keep", "output": {"total": "sub.outputs.total"}}
        ]),
    ));
    let tasks = json!({"tasks": [{"title": "bonjour", "assignee": "owner", "category": "notes"}]});
    let expect = |answer: &str| {
        let mut expect = tasks.clone();
        expect["outputs"] = json!({"answer": answer, "total": 7});
        expect
    };
    let mut bad_event = test_case("événement", json!({}), json!({}));
    bad_event.event.payload = json!({"text": 3});
    let report = home.test_cases(
        &proposal,
        &[
            test_case(
                "oui",
                json!({"confirm": "yes", "sub": {"total": 7}}),
                expect("yes"),
            ),
            test_case(
                "non",
                json!({"confirm": "no", "sub": {"total": 7}}),
                expect("no"),
            ),
            test_case(
                "refus",
                json!({"confirm": null, "sub": {"total": 7}}),
                expect("refused"),
            ),
            test_case(
                "tâche",
                json!({"confirm": "yes", "sub": {"total": 7}}),
                json!({"tasks": []}),
            ),
            test_case(
                "hors offre",
                json!({"confirm": "maybe", "sub": {"total": 7}}),
                json!({}),
            ),
            test_case(
                "forme",
                json!({"confirm": 3, "sub": {"total": 7}}),
                json!({}),
            ),
            bad_event,
        ],
    );
    let verdicts: Vec<_> = report.cases.iter().map(|case| case.verdict).collect();
    use TestVerdict::{Fail, Pass};
    assert_eq!(
        verdicts,
        [Pass, Pass, Pass, Fail, Fail, Fail, Fail],
        "{report:#?}"
    );
    assert_eq!(report.cases[3].mismatches[0].code, "task");
    assert_eq!(report.cases[4].mismatches[0].code, "fixture_invalid");
    assert_eq!(report.cases[4].mismatches[0].path, "fixtures/confirm");
    assert_eq!(report.cases[5].mismatches[0].code, "fixture_invalid");
    assert_eq!(report.cases[6].mismatches[0].code, "event");
}

// Given a proposal whose owner picks one item of a computed list
// When its cases give a number of the list, `null`, a number outside it, or a word
// Then the first two run their arm and the others fail as fixture_invalid at that step
#[test]
fn test_cases_pick_an_item_by_its_number() {
    let home = home();
    home.install_note();
    ports(&home);
    let proposal = home.proposed(&crate::engine::runs::tests::choose::choose_workflow());
    let cars = json!({"cars": [{"name": "A", "price": 1, "seller": "x"}, {"name": "B", "price": 2, "seller": "y"}]});
    let case = |answer: Value, expect: Value| {
        test_case("c", json!({"tri": cars.clone(), "which": answer}), expect)
    };
    let report = home.test_cases(
        &proposal,
        &[
            case(json!(2), json!({"outputs": {"chosen": "y", "price": 2}})),
            case(Value::Null, json!({"outputs": {"chosen": "aucune"}})),
            case(json!(3), json!({})),
            case(json!("1"), json!({})),
            case(json!(0), json!({})),
        ],
    );
    let verdicts: Vec<_> = report.cases.iter().map(|case| case.verdict).collect();
    use TestVerdict::{Fail, Pass};
    assert_eq!(verdicts, [Pass, Pass, Fail, Fail, Fail], "{report:#?}");
    for case in &report.cases[2..] {
        assert_eq!(case.mismatches[0].code, "fixture_invalid", "{case:#?}");
        assert_eq!(case.mismatches[0].path, "fixtures/which");
    }
}

// Given a pending modification of an active workflow
// When its cases run, and when too many, none, a settled proposal or a missing one is named
// Then the modification is tested on its proposed version, and the others are refused
#[test]
fn test_cases_support_a_modification_and_refuse_a_bad_request() {
    let home = home();
    home.install_note();
    ports(&home);
    home.activate(&triage_workflow("triage"));
    let mut changed = triage_workflow("triage");
    changed["steps"][0]["decide"]["answers"]["first"] =
        json!([{"id": "first_out", "output": {"urgent": "False"}}]);
    let proposal = home.proposed(&changed);
    let report = home.test_cases(
        &proposal,
        &[test_case(
            "p",
            json!({"triage": "first"}),
            json!({"outputs": {"urgent": false}}),
        )],
    );
    assert_eq!(report.passed, 1);

    let case = test_case("p", json!({"triage": "first"}), json!({}));
    let run = |id: &str, cases: &[TestCase]| home.rt.block_on(home.engine.test_proposal(id, cases));
    assert!(matches!(
        run(&proposal.id, &[]),
        Err(EngineError::Invalid(_))
    ));
    assert!(matches!(
        run(&proposal.id, &vec![case.clone(); 21]),
        Err(EngineError::Invalid(_))
    ));
    assert_eq!(
        run("nope", std::slice::from_ref(&case)).unwrap(),
        TestCasesOutcome::Missing
    );
    home.refuse(&proposal);
    assert_eq!(
        run(&proposal.id, &[case]).unwrap(),
        TestCasesOutcome::Missing
    );
}

fn tested(
    home: &Home,
    proposal: &Made,
    cases: &[TestCase],
) -> Result<TestCasesOutcome, EngineError> {
    home.rt
        .block_on(home.engine.test_proposal(&proposal.id, cases))
}

// Given a test run already holding the engine's single test slot
// When another run is asked for, whether with cases or as a re-run
// Then it is refused as busy before any snapshot is read, and runs once the slot is free
#[test]
fn test_cases_share_one_slot_inside_the_engine() {
    let home = home();
    home.install_note();
    ports(&home);
    let proposal = home.proposed(&triage_workflow("triage"));
    let cases = [test_case("a", json!({"triage": "first"}), json!({}))];
    let slot = Arc::clone(&home.engine.test_runs)
        .try_acquire_owned()
        .unwrap();
    assert_eq!(
        tested(&home, &proposal, &cases).unwrap(),
        TestCasesOutcome::Busy
    );
    assert_eq!(
        home.rt
            .block_on(home.engine.rerun_test_cases(&proposal.id))
            .unwrap(),
        TestCasesOutcome::Busy
    );
    drop(slot);
    ran(tested(&home, &proposal, &cases).unwrap());
}

// Given a case whose event time is before 1970, next to a valid case
// When the batch runs
// Then only that case fails, as an `event` mismatch; the batch is not an error
#[test]
fn test_cases_fail_an_event_before_1970_as_an_event_mismatch() {
    let home = home();
    home.install_note();
    ports(&home);
    let proposal = home.proposed(&triage_workflow("triage"));
    let mut old = test_case("ancien", json!({"triage": "first"}), json!({}));
    old.event.occurred = Some("1969-12-31T23:59:59Z".into());
    let good = test_case("bon", json!({"triage": "first"}), json!({}));
    let report = home.test_cases(&proposal, &[old, good]);
    assert_eq!((report.passed, report.failed), (1, 1), "{report:#?}");
    assert_eq!(report.cases[0].mismatches[0].code, "event");
}

// Given a name of 121 characters, or an expected state that no run has
// When the cases are asked for
// Then the request is invalid and nothing runs; 120 characters is accepted
#[test]
fn test_cases_bound_the_name_and_know_the_run_states() {
    let home = home();
    home.install_note();
    ports(&home);
    let proposal = home.proposed(&triage_workflow("triage"));
    let named = |name: String| test_case(&name, json!({"triage": "first"}), json!({}));
    for case in [
        named("é".repeat(121)),
        test_case("état", json!({"triage": "first"}), json!({"state": "done"})),
    ] {
        assert!(
            matches!(
                tested(&home, &proposal, &[case]),
                Err(EngineError::Invalid(_))
            ),
            "refused"
        );
    }
    home.test_cases(&proposal, &[named("é".repeat(120))]);
}

// Given outputs expected as 1.0 and 2 where the run produced the integer 1
// When the case runs
// Then 1 equals 1.0 by value and only the real difference is reported
#[test]
fn test_cases_compare_numbers_by_value() {
    let home = home();
    home.install_note();
    ports(&home);
    let proposal = home.proposed(&note_workflow(
        "count",
        json!({"n": {"type": "integer"}, "m": {"type": "integer"}}),
        json!([{"id": "emit", "output": {"n": "1", "m": "1"}}]),
    ));
    let report = home.test_cases(
        &proposal,
        &[test_case(
            "valeur",
            json!({}),
            json!({"outputs": {"n": 1.0, "m": 2}}),
        )],
    );
    let found = &report.cases[0].mismatches;
    assert_eq!(found.len(), 1, "{report:#?}");
    assert_eq!(found[0].path, "outputs/m");
}

// Given fixtures keyed by a step that does not exist, next to a real one
// When the case runs
// Then it still passes and the report lists the stray key as an unused_fixture warning
#[test]
fn test_cases_warn_about_fixtures_for_unknown_steps() {
    let home = home();
    home.install_note();
    ports(&home);
    let proposal = home.proposed(&triage_workflow("triage"));
    let report = home.test_cases(
        &proposal,
        &[test_case(
            "fautif",
            json!({"triage": "first", "triege": "second"}),
            json!({}),
        )],
    );
    let case = &report.cases[0];
    assert_eq!(case.verdict, TestVerdict::Pass, "{report:#?}");
    assert_eq!(case.warnings.len(), 1);
    assert_eq!(case.warnings[0].code, "unused_fixture");
    assert_eq!(case.warnings[0].path, "fixtures/triege");
}

// Given a decision answered with a branch it does not list
// When the case runs
// Then it fails as fixture_invalid at that step, not as a failed run
#[test]
fn test_cases_refuse_a_decide_fixture_outside_the_answers() {
    let home = home();
    home.install_note();
    ports(&home);
    let proposal = home.proposed(&triage_workflow("triage"));
    let report = home.test_cases(
        &proposal,
        &[test_case(
            "hors liste",
            json!({"triage": "third"}),
            json!({}),
        )],
    );
    let found = &report.cases[0].mismatches[0];
    assert_eq!(
        (found.code.as_str(), found.path.as_str()),
        ("fixture_invalid", "fixtures/triage")
    );
}

// Given a proposal no case has run on, then one run of two cases
// When the owner re-runs the kept cases
// Then without a first run the outcome says no cases are kept; after it, the same cases run again
#[test]
fn test_cases_are_kept_and_can_be_rerun_exactly() {
    let home = home();
    home.install_note();
    ports(&home);
    let proposal = home.proposed(&triage_workflow("triage"));
    assert_eq!(
        home.rt
            .block_on(home.engine.rerun_test_cases(&proposal.id))
            .unwrap(),
        TestCasesOutcome::NoKeptCases
    );
    let first = home.test_cases(
        &proposal,
        &[
            test_case(
                "a",
                json!({"triage": "first"}),
                json!({"outputs": {"urgent": true}}),
            ),
            test_case(
                "b",
                json!({"triage": "second"}),
                json!({"outputs": {"urgent": true}}),
            ),
        ],
    );
    let again = ran(home
        .rt
        .block_on(home.engine.rerun_test_cases(&proposal.id))
        .unwrap());
    assert_eq!(again.cases, first.cases);
    assert_eq!((again.passed, again.failed), (1, 1));
}
