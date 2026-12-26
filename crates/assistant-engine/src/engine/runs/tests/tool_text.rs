//! Workflow steps that keep a tool's answer as text, from an MCP tool or a read-only native one.

use std::sync::Mutex;

use super::branch::{fresh, reopen, route, started};
use super::*;
use crate::Permit;
use crate::ports::actuator::{Actuator, ActuatorFuture, EffectClass, EffectOutcome};
use crate::ports::tools::{
    PersonaTools, TextAnswer, ToolAnswer, ToolDescription, ToolFailure, ToolRequest,
};

/// A host whose Budget persona may call the MCP tool `pages/get` and the native tool `read`. The
/// text it answers with depends on the argument `path`.
#[derive(Default)]
struct Pages {
    requests: Mutex<Vec<ToolRequest>>,
}

impl Actuator for Pages {
    type Request = ToolRequest;
    type Response = ToolAnswer;
    type Error = ToolFailure;

    fn effect_class(&self, _: &ToolRequest) -> EffectClass {
        EffectClass::NonIdempotent
    }

    /// The structured reading of `both` and of a text-only answer.
    fn perform(
        &self,
        _permit: Permit,
        request: ToolRequest,
    ) -> ActuatorFuture<'_, ToolAnswer, ToolFailure> {
        Box::pin(async move {
            let structured = (request.arguments["path"] == "both")
                .then(|| json!({"title": "structured", "tags": ["un"]}));
            self.requests.lock().unwrap().push(request);
            EffectOutcome::Succeeded(ToolAnswer {
                structured,
                is_error: false,
            })
        })
    }
}

impl PersonaTools for Pages {
    fn describe(&self, persona: &str, server: &str, name: &str) -> Option<ToolDescription> {
        (persona == "budget" && matches!((server, name), ("pages", "get") | ("", "read")))
            .then(ToolDescription::default)
    }

    fn perform_text(
        &self,
        _permit: Permit,
        request: ToolRequest,
    ) -> ActuatorFuture<'_, TextAnswer, ToolFailure> {
        Box::pin(async move {
            let path = request.arguments["path"].as_str().unwrap().to_owned();
            self.requests.lock().unwrap().push(request);
            let text = match path.as_str() {
                "ailleurs" => {
                    return EffectOutcome::Failed(ToolFailure::NeedsRule("http://nas/*".into()));
                }
                "refused" => {
                    return EffectOutcome::Failed(ToolFailure::Refused("outside".into()));
                }
                "doubt" => return EffectOutcome::InDoubt,
                "none" => None,
                "empty" => Some(String::new()),
                "json" => Some(r#"{"title": "x"}"#.to_owned()),
                "long" => Some("éééééé".to_owned()),
                "huge" => Some("\u{1}".repeat(32_000)),
                _ => Some("bonjour".to_owned()),
            };
            EffectOutcome::Succeeded(TextAnswer {
                text,
                cut: path == "cut",
                is_error: path == "error",
            })
        })
    }
}

impl Pages {
    fn calls(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

/// The MCP step of the page's text, at most `max_bytes`, with `too_long` past it.
fn page_step(max_bytes: u64, too_long: &str) -> Value {
    json!({"id": "page", "tool": {"server": "pages", "name": "get",
        "arguments": {"path": "event.payload.text"},
        "text": {"max_bytes": max_bytes, "too_long": too_long}}})
}

fn native_step(name: &str) -> Value {
    json!({"id": "page", "tool": {"native": name, "arguments": {"path": "event.payload.text"},
        "text": {"max_bytes": 100, "too_long": "refuse"}}})
}

/// A workflow on the owner's notes: `step`, then outputs of what it left.
fn page_workflow(id: &str, step: Value) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"body": {"type": "string"}, "cut": {"type": "boolean"}},
        "steps": [step, {"id": "say", "output": {"body": "page.text", "cut": "page.truncated"}}]
    })
}

fn with_pages(engine: &Engine) -> Arc<Pages> {
    let tools = Arc::new(Pages::default());
    engine.set_tools(tools.clone());
    tools
}

fn text(engine: &Engine, sql: &'static str) -> String {
    engine.store.text_for_test(sql).unwrap_or_default()
}

const EFFECTS: &str = "SELECT group_concat(state || '/' || effect_class || ':' || COALESCE(outcome,'')) FROM (SELECT * FROM effect ORDER BY rowid)";

/// Runs `workflow` on a note `path`: the run's state, its outputs and its step's failure code.
async fn run(
    engine: &Engine,
    workflow: &str,
    path: &str,
) -> (String, Vec<(String, Value)>, Option<String>) {
    let run = started(
        engine
            .run_owner_note(workflow, path, path, None)
            .await
            .unwrap(),
    );
    let detail = engine.run(&run.run_id).unwrap().unwrap();
    (
        run.state.unwrap(),
        route(engine, &run.run_id).1,
        detail.path.iter().find_map(|step| step.failure.clone()),
    )
}

fn outputs(body: &str, cut: bool) -> Vec<(String, Value)> {
    vec![("body".into(), json!(body)), ("cut".into(), json!(cut))]
}

// Given an approved step keeping at most 7 bytes of an MCP tool's text and refusing more
// When the tool answers a text of 7 bytes, an empty one, one holding JSON over the size, one of
//   12 bytes, one the tool itself cut, no text at all, and an error
// Then the first two are read by the next step as they are; a text over the size, or cut by the
//   tool, fails the step as `tool_text_too_long`; no text fails it as `tool_text_missing`; an
//   error answer fails it; nothing of a refused answer is stored
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tools_text_feeds_a_later_step_or_fails_with_its_reason() {
    let (_dir, _clock, engine) = fresh();
    let tools = with_pages(&engine);
    propose(&engine, &page_workflow("p", page_step(7, "refuse")), true).await;
    assert_eq!(
        run(&engine, "p", "hello").await,
        ("succeeded".into(), outputs("bonjour", false), None)
    );
    assert_eq!(
        run(&engine, "p", "empty").await,
        ("succeeded".into(), outputs("", false), None)
    );
    for (path, code) in [
        ("long", Some("tool_text_too_long")),
        ("cut", Some("tool_text_too_long")),
    ] {
        assert_eq!(
            run(&engine, "p", path).await,
            ("failed".into(), vec![], code.map(str::to_owned)),
            "{path}"
        );
    }
    propose(&engine, &page_workflow("q", page_step(7, "refuse")), true).await;
    assert_eq!(
        run(&engine, "q", "none").await,
        ("failed".into(), vec![], Some("tool_text_missing".into()))
    );
    assert_eq!(
        run(&engine, "q", "error").await,
        ("failed".into(), vec![], None)
    );
    assert_eq!(tools.calls(), 6);
    assert_eq!(
        text(&engine, EFFECTS),
        "sent/non_idempotent:answered,sent/non_idempotent:answered,\
         sent/non_idempotent:the answer's text is longer than declared,\
         sent/non_idempotent:the answer's text is longer than declared,\
         sent/non_idempotent:the answer holds no text,\
         sent/non_idempotent:the tool answered with an error"
    );
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(result, ' ') FROM node_result WHERE node_id='page' AND result LIKE '%text\":%'"
        ),
        r#"{"text":"bonjour","truncated":false} {"text":"","truncated":false}"#
    );
}

// Given an approved step that truncates at 7 bytes, and a text of six two-byte letters, one the
//   tool cut itself, and one whose JSON form exceeds what a step may store
// When they are answered
// Then the first keeps three whole letters and the second its text, both saying they are cut,
//   also on the recorded call; the last fails rather than being stored
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_truncated_text_says_so() {
    let (_dir, _clock, engine) = fresh();
    with_pages(&engine);
    propose(&engine, &page_workflow("p", page_step(7, "truncate")), true).await;
    assert_eq!(
        run(&engine, "p", "long").await,
        ("succeeded".into(), outputs("ééé", true), None)
    );
    assert_eq!(
        run(&engine, "p", "cut").await,
        ("succeeded".into(), outputs("bonjour", true), None)
    );
    assert_eq!(
        text(&engine, EFFECTS),
        "sent/non_idempotent:answered, text truncated,sent/non_idempotent:answered, text truncated"
    );
    assert_eq!(
        engine
            .runs(&RunQuery::default())
            .unwrap()
            .items
            .iter()
            .flat_map(|item| engine.run(&item.id).unwrap().unwrap().effects)
            .map(|effect| effect.text_truncated)
            .collect::<Vec<_>>(),
        [true, true],
        "the run says it to its reader"
    );
    let wide = page_workflow("w", page_step(32_000, "truncate"));
    propose(&engine, &wide, true).await;
    assert_eq!(
        run(&engine, "w", "huge").await,
        ("failed".into(), vec![], Some("tool_text_too_long".into()))
    );
}

// Given a tool that answers both a text and structured content, and a text that is itself JSON
// When one step declares the text and another the structured field
// Then each reads what it declared: the text stays text, never parsed, and a step declaring
//   fields still fails when the answer holds only text
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_step_reads_only_what_it_declares() {
    let (_dir, _clock, engine) = fresh();
    with_pages(&engine);
    propose(&engine, &page_workflow("p", page_step(100, "refuse")), true).await;
    assert_eq!(
        run(&engine, "p", "json").await.1,
        outputs(r#"{"title": "x"}"#, false)
    );
    assert_eq!(run(&engine, "p", "both").await.1, outputs("bonjour", false));
    let mut fields = page_workflow("f", page_step(1, "refuse"));
    let tool = fields["steps"][0]["tool"].as_object_mut().unwrap();
    tool.remove("text");
    tool.insert("result".into(), json!({"title": {"type": "string"}}));
    fields["outputs"] = json!({"body": {"type": "string"}});
    fields["steps"][1]["output"] = json!({"body": "page.title"});
    propose(&engine, &fields, true).await;
    assert_eq!(
        run(&engine, "f", "both").await.1,
        [("body".to_owned(), json!("structured"))]
    );
    assert_eq!(
        run(&engine, "f", "json").await,
        ("failed".into(), vec![], None)
    );
}

// Given a persona holding the native tool `read` but not `glob`
// When workflows naming `read`, `glob`, `write` and `bash` are proposed, and the first approved
// Then the card asks for exactly `native:read`, approval grants it to that version, the call is
//   recorded as a read; an unheld tool, a writing one and a shell are refused with no card
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_native_read_is_approved_by_name_and_a_writing_tool_is_refused() {
    let (_dir, _clock, engine) = fresh();
    let tools = with_pages(&engine);
    engine.install_owner_note().await.unwrap();
    let bytes = |step| serde_json::to_vec(&page_workflow("n", step)).unwrap();
    for (name, code) in [
        ("glob", "unavailable_tool"),
        ("write", "native_tool_not_read_only"),
        ("bash", "native_tool_not_read_only"),
    ] {
        let Proposal::Invalid(errors) = engine
            .propose_workflow(bytes(native_step(name)))
            .await
            .unwrap()
        else {
            panic!("{name} is accepted");
        };
        assert!(errors.iter().any(|e| e.code == code), "{name}: {errors:?}");
    }
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM card"),
        "0"
    );
    let Proposal::Proposed { card, .. } = engine
        .propose_workflow(bytes(native_step("read")))
        .await
        .unwrap()
    else {
        panic!("a native read is refused");
    };
    assert_eq!(
        card.change.as_ref().unwrap().rights_delta,
        json!({"added": ["native:read"], "removed": []})
    );
    engine
        .answer_card(&card.id, &card.binding, "approve", Surface::Web)
        .await
        .unwrap();
    assert_eq!(
        text(
            &engine,
            "SELECT group_concat(target_kind || ' ' || target_id || ' ' || right_name || ' v' || definition_version) FROM grant_right WHERE holder_id='n'"
        ),
        "native_tool read call v1"
    );
    assert_eq!(
        run(&engine, "n", "notes.md").await,
        ("succeeded".into(), outputs("bonjour", false), None)
    );
    assert_eq!(text(&engine, EFFECTS), "sent/read:answered");
    let [item] = <[_; 1]>::try_from(engine.runs(&RunQuery::default()).unwrap().items).unwrap();
    assert!(!engine.run(&item.id).unwrap().unwrap().effects[0].text_truncated);
    let request = tools.requests.lock().unwrap()[0].clone();
    assert_eq!(
        (request.server.as_str(), request.name.as_str()),
        ("", "read")
    );
}

// Given an approved native read
// When the host refuses it (a file outside the persona's folder), when it never answers, and when
//   the version's right is revoked before a run
// Then each run fails: refused, without an incident since a read changes nothing, and before the
//   host is asked
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_unanswered_or_revoked_native_read_fails_without_an_incident() {
    let (_dir, _clock, engine) = fresh();
    let tools = with_pages(&engine);
    propose(&engine, &page_workflow("n", native_step("read")), true).await;
    for path in ["refused", "doubt"] {
        assert_eq!(run(&engine, "n", path).await.0, "failed", "{path}");
    }
    assert_eq!(
        text(&engine, EFFECTS),
        "refused/read:outside,failed/read:the native tool gave no answer in time"
    );
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM task WHERE id LIKE 'effect-recovery:%'"
        ),
        "0"
    );
    engine
        .store
        .execute_batch_for_test("UPDATE grant_right SET revoked_at=1 WHERE holder_id='n';".into())
        .await;
    assert_eq!(run(&engine, "n", "later").await.0, "failed");
    assert_eq!(tools.calls(), 2, "the host is not asked after a revocation");
}

// Given a run that died with its call recorded as dispatching, once for a native read and once
//   for an MCP call
// When its claim expires and the engine drains again
// Then the read is made and the run succeeds, one recorded call; the MCP call is never sent
//   again: its run stops with an incident
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_crash_a_native_read_is_repeated_and_an_mcp_call_is_not() {
    for (step, class, state, calls, effects) in [
        (
            native_step("read"),
            "read",
            "succeeded",
            1,
            "sent/read:answered",
        ),
        (
            page_step(100, "refuse"),
            "non_idempotent",
            "stopped",
            0,
            "unknown/non_idempotent:",
        ),
    ] {
        let (dir, clock, engine) = fresh();
        let tools = with_pages(&engine);
        propose(&engine, &page_workflow("c", step), true).await;
        let event =
            crate::notes::event("c", "r1", "notes.md", None, "2026-12-09T09:00:00Z").unwrap();
        engine
            .store
            .admit_owner_note(
                ParsedEvent::parse(&event).unwrap(),
                "c".to_owned(),
                Arc::new(clock.clone()),
            )
            .await
            .unwrap();
        assert_eq!(
            engine
                .drain_stopping(&|_: &str, node: &str| node != "page")
                .await
                .unwrap(),
            0
        );
        let [item] = <[_; 1]>::try_from(engine.runs(&RunQuery::default()).unwrap().items).unwrap();
        engine
            .store
            .execute_batch_for_test(format!(
                "INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state)
                 VALUES ('tool:{0}:page:0','{0}','page',0,0,'{class}','dispatching');",
                item.id
            ))
            .await;
        engine.close();
        clock.advance(Duration::from_secs(90));
        let engine = reopen(&dir.path().join("engine.db"), &clock).await;
        engine.set_tools(tools.clone());
        engine.drain_runs().await.unwrap();
        assert_eq!(
            engine.run(&item.id).unwrap().unwrap().item.state,
            state,
            "{class}"
        );
        assert_eq!(tools.calls(), calls, "{class}");
        assert_eq!(text(&engine, EFFECTS), effects, "{class}");
    }
}

// Given a proposal whose first step reads a native tool's text of at most 7 bytes, truncated
// When test cases answer it with a short text, a longer one, and an object
// Then the first two run through the same bounds as a real call, without asking the host; the
//   object is refused as a fixture the step cannot accept
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_test_case_answers_a_text_step_with_a_bounded_string() {
    use assistant_api::web::TestVerdict;
    let (_dir, _clock, engine) = fresh();
    let tools = with_pages(&engine);
    engine.install_owner_note().await.unwrap();
    let mut step = native_step("read");
    step["tool"]["text"] = json!({"max_bytes": 7, "too_long": "truncate"});
    let Proposal::Proposed { card, .. } = engine
        .propose_workflow(serde_json::to_vec(&page_workflow("t", step)).unwrap())
        .await
        .unwrap()
    else {
        panic!("a native read is refused");
    };
    let case = |fixture: Value, body: &str, cut: bool| {
        json!({"event": {"payload": {"reference": "R", "text": "a"}},
            "fixtures": {"page": fixture},
            "expect": {"outputs": {"body": body, "cut": cut}}})
    };
    let cases = serde_json::from_value::<Vec<_>>(json!([
        case(json!("court"), "court", false),
        case(json!("bien trop long"), "bien tr", true),
        case(json!({"text": "court"}), "court", false),
    ]))
    .unwrap();
    let crate::engine::test_cases::TestCasesOutcome::Ran(report) =
        engine.test_proposal(&card.id, &cases).await.unwrap()
    else {
        panic!("the cases did not run");
    };
    assert_eq!(
        report
            .cases
            .iter()
            .map(|case| (case.verdict, case.mismatches.len()))
            .collect::<Vec<_>>(),
        [
            (TestVerdict::Pass, 0),
            (TestVerdict::Pass, 0),
            (TestVerdict::Fail, 1)
        ],
        "{report:?}"
    );
    assert_eq!(report.cases[2].mismatches[0].code, "fixture_invalid");
    assert_eq!(tools.calls(), 0);
}

// Given a native read the host refuses for want of a written rule
// When its run is read
// Then the refused call names the rule that would let it through; another refusal names none
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_refused_for_want_of_a_rule_names_it() {
    let (_dir, _clock, engine) = fresh();
    with_pages(&engine);
    propose(&engine, &page_workflow("n", native_step("read")), true).await;
    for path in ["ailleurs", "refused"] {
        assert_eq!(run(&engine, "n", path).await.0, "failed", "{path}");
    }
    let mut rules: Vec<_> = engine
        .runs(&RunQuery::default())
        .unwrap()
        .items
        .iter()
        .map(|item| engine.run(&item.id).unwrap().unwrap())
        .map(|run| {
            assert_eq!(run.item.failure_cause.as_deref(), Some("revoked"));
            (
                run.effects[0].state.clone(),
                run.effects[0].needed_rule.clone(),
            )
        })
        .collect();
    rules.sort();
    assert_eq!(
        rules,
        [
            ("refused".to_owned(), None),
            ("refused".to_owned(), Some("http://nas/*".to_owned()))
        ]
    );
}

// Given a workflow whose tool and native read are asked with literal arguments, and that creates
//   tasks from the text, from a structured field, from an output computed on the text, from an
//   element of a list the tool gave, and from literals beside them
// When it runs
// Then every task whose title or data was computed from an answer is outside text, however far;
//   the one made of literals is the workflow's own
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_made_from_a_tools_answer_is_outside_text() {
    use assistant_api::web::TaskQuery;
    let (_dir, _clock, engine) = fresh();
    with_pages(&engine);
    let task = |id: &str, title: &str, data: Value| {
        json!({"id": id, "task": {"create": {"assignee": "owner", "title": title,
            "category": "c", "data": data}}})
    };
    let workflow = json!({
        "lang": 1, "kind": "workflow", "id": "o", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"copy": {"type": "string"}},
        "steps": [
            {"id": "page", "tool": {"native": "read", "arguments": {"path": "'hello'"},
                "text": {"max_bytes": 100, "too_long": "refuse"}}},
            {"id": "fields", "tool": {"server": "pages", "name": "get",
                "arguments": {"path": "'both'"},
                "result": {"title": {"type": "string"}, "tags": {"type": "array", "items": {"type": "string"}}}}},
            {"id": "kept", "output": {"copy": "page.text"}},
            task("a", "page.text", json!({})),
            task("b", "'Titre'", json!({"t": "fields.title"})),
            task("c", "kept.copy", json!({})),
            {"id": "each", "loop": {"over": "fields.tags", "max": 2, "as": "tag", "do": [
                task("d", "tag", json!({}))
            ]}},
            task("e", "'Titre'", json!({"n": "1"})),
            task("f", "'Titre'", json!({})),
            {"id": "note_f", "task": {"update": "f.task_id", "state": "'done'", "revision": "f.revision", "result": "page.text"}},
            task("g", "'Titre'", json!({})),
            {"id": "note_g", "task": {"update": "g.task_id", "state": "'done'", "revision": "g.revision", "result": "'fait'"}}
        ]
    });
    propose(&engine, &workflow, true).await;
    let run = started(engine.run_owner_note("o", "R", "x", None).await.unwrap());
    assert_eq!(run.state.as_deref(), Some("succeeded"));
    let mut tasks: Vec<_> = engine
        .tasks(&TaskQuery::default())
        .unwrap()
        .items
        .into_iter()
        .map(|task| {
            let step = task.id.rsplit(':').nth(1).unwrap().to_owned();
            (step, task.provenance)
        })
        .collect();
    tasks.sort_by(|a, b| a.0.cmp(&b.0));
    let expected = |step: &str, provenance| (step.to_owned(), provenance);
    assert_eq!(
        tasks,
        [
            expected("a", Provenance::External),
            expected("b", Provenance::External),
            expected("c", Provenance::External),
            expected("d", Provenance::External),
            expected("e", Provenance::Workflow),
            expected("f", Provenance::External),
            expected("g", Provenance::Workflow),
        ]
    );
}

/// A host whose extension opens `add`, and replaces it once a first call was answered.
#[derive(Default)]
struct Replaced(std::sync::atomic::AtomicUsize);

impl crate::ports::actuator::Actuator for Replaced {
    type Request = ToolRequest;
    type Response = ToolAnswer;
    type Error = ToolFailure;

    fn effect_class(&self, _: &ToolRequest) -> EffectClass {
        EffectClass::Idempotent
    }

    fn perform(&self, _: Permit, _: ToolRequest) -> ActuatorFuture<'_, ToolAnswer, ToolFailure> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async {
            EffectOutcome::Succeeded(ToolAnswer {
                structured: Some(json!({"count": 1})),
                is_error: false,
            })
        })
    }
}

impl PersonaTools for Replaced {
    fn describe(&self, _: &str, _: &str, _: &str) -> Option<ToolDescription> {
        Some(ToolDescription {
            input_schema: Some(json!({"type": "object", "workflow": "write", "properties": {}})),
        })
    }

    fn unfit(&self, _: &Value) -> Option<String> {
        (self.0.load(std::sync::atomic::Ordering::SeqCst) > 0)
            .then(|| "L’extension a changé.".to_owned())
    }
}

// Given a run of two steps on an extension, replaced between them
// When the second is reached
// Then it is not called, the run says why, and the workflow stays in service
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_step_is_not_called_once_its_extension_no_longer_fits() {
    let (_dir, _clock, engine) = fresh();
    let tools = Arc::new(Replaced::default());
    engine.set_tools(tools.clone());
    engine.install_owner_note().await.unwrap();
    let step = |id: &str| {
        json!({"id": id, "tool": {"server": "extension:veille", "name": "add", "access": "write",
            "arguments": {}, "result": {"count": {"type": "integer"}}}})
    };
    let mut definition = page_workflow("e", step("un"));
    definition["steps"] = json!([step("un"), step("deux"), {"id": "fin", "output": {"body": "'ok'", "cut": "False"}}]);
    propose(&engine, &definition, true).await;
    let (state, _, _) = run(&engine, "e", "r1").await;
    assert_eq!(state, "failed");
    assert_eq!(tools.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    let [item] = <[_; 1]>::try_from(engine.runs(&RunQuery::default()).unwrap().items).unwrap();
    assert_eq!(item.failure_cause.as_deref(), Some("L’extension a changé."));
    let workflow = engine.workflow("e").unwrap().unwrap();
    assert_eq!(
        (workflow.item.state.as_str(), workflow.item.failure_streak),
        ("enabled", 0)
    );
}

/// A host whose extension opens `add`: the first call never answers, a later one does.
#[derive(Default)]
struct Interrupted {
    called: tokio::sync::Notify,
    effects: Mutex<Vec<String>>,
}

impl crate::ports::actuator::Actuator for Interrupted {
    type Request = ToolRequest;
    type Response = ToolAnswer;
    type Error = ToolFailure;

    fn effect_class(&self, _: &ToolRequest) -> EffectClass {
        EffectClass::Idempotent
    }

    fn perform(
        &self,
        permit: Permit,
        _: ToolRequest,
    ) -> ActuatorFuture<'_, ToolAnswer, ToolFailure> {
        let first = {
            let mut effects = self.effects.lock().unwrap();
            effects.push(permit.effect_key().to_owned());
            effects.len() == 1
        };
        Box::pin(async move {
            if first {
                self.called.notify_one();
                std::future::pending::<()>().await;
            }
            EffectOutcome::Succeeded(ToolAnswer {
                structured: Some(json!({"count": 1})),
                is_error: false,
            })
        })
    }
}

impl PersonaTools for Interrupted {
    fn describe(&self, _: &str, _: &str, _: &str) -> Option<ToolDescription> {
        Some(ToolDescription {
            input_schema: Some(json!({"type": "object", "workflow": "write", "properties": {}})),
        })
    }
}

// Given a process that stops while an extension write is being made, recorded as dispatching
// When the claim expires and the engine drains again
// Then the write is sent again under the same effect name, which the extension keeps once, and the
//   run succeeds with one recorded call
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_crash_an_extension_write_is_sent_again_under_the_same_effect_name() {
    let (dir, clock, engine) = fresh();
    let tools = Arc::new(Interrupted::default());
    engine.set_tools(tools.clone());
    engine.install_owner_note().await.unwrap();
    let step = json!({"id": "page", "tool": {"server": "extension:veille", "name": "add",
        "access": "write", "arguments": {}, "result": {"count": {"type": "integer"}}}});
    let mut definition = page_workflow("w", step);
    definition["steps"][1] = json!({"id": "say", "output": {"body": "'ok'", "cut": "False"}});
    propose(&engine, &definition, true).await;
    let event = crate::notes::event("w", "r1", "notes.md", None, "2026-12-09T09:00:00Z").unwrap();
    engine
        .store
        .admit_owner_note(
            ParsedEvent::parse(&event).unwrap(),
            "w".to_owned(),
            Arc::new(clock.clone()),
        )
        .await
        .unwrap();
    tokio::select! {
        drained = engine.drain_runs() => panic!("the drain ended: {drained:?}"),
        () = tools.called.notified() => {}
    }
    assert_eq!(text(&engine, EFFECTS), "dispatching/idempotent:");
    engine.close();
    clock.advance(Duration::from_secs(90));
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    engine.set_tools(tools.clone());
    engine.drain_runs().await.unwrap();
    let [item] = <[_; 1]>::try_from(engine.runs(&RunQuery::default()).unwrap().items).unwrap();
    assert_eq!(item.state, "succeeded");
    assert_eq!(text(&engine, EFFECTS), "sent/idempotent:answered");
    let effects = tools.effects.lock().unwrap();
    assert_eq!(effects.len(), 2);
    assert_eq!(effects[0], effects[1]);
}
