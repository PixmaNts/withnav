//! The agent loop on the rule-based permission path, end to end: scripted
//! model responses, scripted permission flows or the built-in flow over a
//! fake instinct, and the decision table.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::agent::actor::AgentActor;
use crate::agent::flow_hook::{
    FlowAction, FlowVerdict, PermissionCallContext, PermissionVerdict, ProtectedCheck, RuleResult,
    ToolCallFlows,
};
use crate::agent::permissions::PermissionOrigin;
use crate::agent::permissions::{PermissionDecision, PermissionError};
use crate::agent::run_loop::tests::{
    MockServer, calls_chunk, make_actor, registry_gated, spawn_mock, text_chunk, tool_result_of,
};
use crate::agent::run_loop::*;
use crate::permission::decisions::{DecisionFilter, Outcome};
use crate::permission::rules::{Effect, RuleFilter, RuleOrigin, RuleScope};
use crate::provider::test_support::{http_sse, sse_body};

/// Scripted permission flows that count what they are asked.
#[derive(Debug)]
pub(crate) struct FakeFlows {
    mode: &'static str,
    check: ProtectedCheck,
    asked: AtomicUsize,
    checked: AtomicUsize,
}

impl FakeFlows {
    pub(crate) fn new(mode: &'static str) -> Self {
        Self::with_check(mode, ProtectedCheck::Unavailable)
    }

    fn with_check(mode: &'static str, check: ProtectedCheck) -> Self {
        Self {
            mode,
            check,
            asked: AtomicUsize::new(0),
            checked: AtomicUsize::new(0),
        }
    }

    pub(crate) fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    fn checked(&self) -> usize {
        self.checked.load(Ordering::SeqCst)
    }
}

impl ToolCallFlows for FakeFlows {
    fn permission_pre_call<'a>(
        &'a self,
        ctx: PermissionCallContext,
        rule: RuleResult,
        _: &'a CancellationToken,
    ) -> futures::future::BoxFuture<'a, PermissionVerdict> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            let ask = FlowVerdict::AskCaptain {
                note: "flow asks".into(),
                flow: "test".into(),
                run_id: "run".into(),
            };
            let verdict = match self.mode {
                "allow" => FlowVerdict::Allow,
                "deny" => FlowVerdict::Deny {
                    note: "flow denied".into(),
                },
                "ask" => ask,
                "timeout" => std::future::pending().await,
                // The flows had nothing to say: the rule's result applies.
                _ if rule == RuleResult::Allow && !ctx.protected => FlowVerdict::Allow,
                _ => ask,
            };
            // A scripted verdict is the flow's own; the default applies the rule.
            let own = matches!(self.mode, "allow" | "deny" | "ask");
            let action = if own {
                match &verdict {
                    FlowVerdict::Allow => FlowAction::Allow,
                    FlowVerdict::Deny { .. } => FlowAction::Deny,
                    FlowVerdict::AskCaptain { .. } => FlowAction::AskCaptain,
                }
            } else {
                FlowAction::ApplyRule
            };
            PermissionVerdict {
                verdict,
                flows: vec![crate::agent::flow_hook::PermissionFlowAnswer {
                    flow: "test".into(),
                    run_id: "run".into(),
                    action,
                    used_rule: !own,
                    scores: Default::default(),
                    definition_digest: String::new(),
                    model: String::new(),
                }],
            }
        })
    }

    fn protected_check<'a>(
        &'a self,
        _: PermissionCallContext,
        _: &'a CancellationToken,
    ) -> futures::future::BoxFuture<'a, ProtectedCheck> {
        self.checked.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { self.check })
    }
}

/// A build actor in a canonical temporary workspace, with its own config and
/// data directories for the fixed floor.
fn actor_with(flows: Option<Arc<FakeFlows>>) -> AgentActor {
    let mut actor = make_actor(
        "http://127.0.0.1:1/v1".into(),
        registry_gated(),
        CancellationToken::new(),
    );
    actor.role = Some(
        crate::agent::definitions::Agents::builtin()
            .get("build")
            .unwrap()
            .clone(),
    );
    let ws = crate::tools::canonical_path(&actor.tool_context.workspace).unwrap();
    actor.tool_context.workspace = ws.clone();
    actor.tool_context.writable_roots = vec![ws.clone()];
    let home = tempfile::tempdir().unwrap().keep().canonicalize().unwrap();
    std::fs::create_dir_all(home.join("config")).unwrap();
    actor.permission_dirs = crate::agent::actor::PermissionDirs {
        config: Some(home.join("config")),
        data: Some(home.join("data")),
        // The test workspaces live in the system temp directory.
        temp: Vec::new(),
    };
    actor.permission_session = "session".into();
    actor.tool_flows = flows.map(|flows| flows as Arc<dyn ToolCallFlows>);
    actor
}

async fn script(actor: &mut AgentActor, responses: Vec<Vec<u8>>) -> MockServer {
    let server = spawn_mock(responses).await;
    actor.provider.base_url = server.url.clone();
    server
}

fn calls(calls: &[(&str, &str, serde_json::Value)]) -> Vec<u8> {
    http_sse(&sse_body(&[&calls_chunk(calls)]))
}

fn done(text: &str) -> Vec<u8> {
    http_sse(&sse_body(&[&text_chunk(text)]))
}

async fn run(actor: &mut AgentActor) -> RunOutcome {
    actor.push_user("go");
    run_agent(actor, &mut |_| {}).await.unwrap()
}

/// The `approved_by` of every tool post-call, in order.
async fn run_observed(actor: &mut AgentActor) -> (RunOutcome, Vec<serde_json::Value>) {
    actor.push_user("go");
    let mut approved = Vec::new();
    let outcome = run_agent(actor, &mut |event| {
        if let AgentEvent::PostCall { result, .. } = event {
            approved.push(result.metadata["approved_by"].clone());
        }
    })
    .await
    .unwrap();
    (outcome, approved)
}

fn decisions(actor: &AgentActor) -> Vec<crate::permission::decisions::Decision> {
    let store = actor.permission_store.as_ref().unwrap();
    // Decision rows are written off the call path, so wait for the writes in
    // flight before reading the table: a rule denial is a decision and must
    // be found here without polling.
    store.settled();
    let mut rows = store
        .list_decisions(&DecisionFilter::default(), 100)
        .unwrap();
    rows.reverse();
    rows
}

fn add_rule(actor: &AgentActor, action: &str, resource: &str, effect: Effect) {
    actor
        .permission_store
        .as_ref()
        .unwrap()
        .add(
            action,
            resource,
            effect,
            RuleScope::Global,
            RuleOrigin::Manual,
        )
        .unwrap();
}

fn bash(id: &str, command: &str) -> (String, String, serde_json::Value) {
    (id.into(), "bash".into(), json!({ "command": command }))
}

/// A command that creates `path`. Slashes: bash drops the backslashes of a bare Windows path.
fn touch(path: &std::path::Path) -> String {
    format!("touch '{}'", path.display().to_string().replace('\\', "/"))
}

fn owned(calls: &[(String, String, serde_json::Value)]) -> Vec<u8> {
    let borrowed: Vec<_> = calls
        .iter()
        .map(|(id, name, args)| (id.as_str(), name.as_str(), args.clone()))
        .collect();
    self::calls(&borrowed)
}

#[tokio::test]
async fn no_rule_and_a_flow_allow_runs_once_with_flow_provenance() {
    let flows = Arc::new(FakeFlows::new("allow"));
    let mut actor = actor_with(Some(flows.clone()));
    script(
        &mut actor,
        vec![owned(&[bash("b1", "echo hi")]), done("ok")],
    )
    .await;
    let (outcome, approved) = run_observed(&mut actor).await;
    assert!(matches!(outcome, RunOutcome::Done(_)), "{outcome:?}");
    assert_eq!(approved, [json!("flow")]);
    assert_eq!(flows.asked(), 1, "one decision, one flow run");
    let rows = decisions(&actor);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].outcome, Outcome::Allowed);
    assert_eq!(rows[0].approved_by.as_deref(), Some("flow"));
    assert_eq!(rows[0].flow_verdict.as_deref(), Some("allow"));
}

#[tokio::test(start_paused = true)]
async fn no_rule_and_a_flow_that_never_answers_asks_the_captain() {
    let flows = Arc::new(FakeFlows::new("timeout"));
    let mut actor = actor_with(Some(flows.clone()));
    script(&mut actor, vec![owned(&[bash("b1", "echo hi")])]).await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("a silent flow applies the rule, and no rule asks");
    };
    assert!(!request.requires_captain, "a flow question is bypassable");
    assert_eq!(
        request.always_label.as_deref(),
        Some("Always (project): bash echo *")
    );
    let rows = decisions(&actor);
    assert_eq!(rows[0].outcome, Outcome::Pending);
    assert_eq!(rows[0].flow_verdict.as_deref(), Some("apply_rule"));
}

#[tokio::test]
async fn a_deny_rule_denies_under_bypass_without_asking_any_flow() {
    let flows = Arc::new(FakeFlows::new("allow"));
    let mut actor = actor_with(Some(flows.clone()));
    actor.bypass.lock().unwrap().enabled = true;
    add_rule(&actor, "bash", "rm *", Effect::Deny);
    let target = actor.tool_context.workspace.join("keep");
    std::fs::write(&target, "x").unwrap();
    script(
        &mut actor,
        vec![owned(&[bash("b1", "rm -f keep")]), done("ok")],
    )
    .await;
    assert!(matches!(run(&mut actor).await, RunOutcome::Done(_)));
    assert!(target.exists(), "a denied call never runs");
    let result: serde_json::Value =
        serde_json::from_str(&tool_result_of(&actor, "b1").unwrap()).unwrap();
    assert_eq!(result["error"]["code"], "permission_denied");
    assert_eq!(result["metadata"]["denied_by"], "rule");
    assert_eq!(flows.asked(), 0);
    let rows = decisions(&actor);
    assert_eq!(rows[0].outcome, Outcome::Denied);
    assert_eq!(rows[0].effect, Some(Effect::Deny));
}

#[tokio::test]
async fn a_credential_read_asks_under_bypass_and_bypass_cannot_answer_it() {
    let flows = Arc::new(FakeFlows::new("allow"));
    let mut actor = actor_with(Some(flows.clone()));
    actor.bypass.lock().unwrap().enabled = true;
    add_rule(&actor, "*", "*", Effect::Allow);
    std::fs::write(actor.tool_context.workspace.join(".env"), "TOKEN=1").unwrap();
    script(
        &mut actor,
        vec![owned(&[(
            "r1".into(),
            "read".into(),
            json!({"path": ".env"}),
        )])],
    )
    .await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("a credential always asks");
    };
    assert!(request.requires_captain);
    assert_eq!(request.always_label, None, "never saved as a rule");
    assert!(!pending_bypass_eligible(&actor));
    assert!(
        resolve_permission_with_origin(
            &mut actor,
            request.id,
            PermissionDecision::AllowOnce,
            PermissionOrigin::Bypass,
            &mut |_| {}
        )
        .await
        .is_err()
    );
    assert!(actor.has_pending());
    assert_eq!(flows.asked(), 0);
    assert!(decisions(&actor)[0].command_matches.is_array());
}

#[tokio::test]
async fn a_config_write_runs_only_on_a_passed_protected_check() {
    for (check, runs) in [
        (ProtectedCheck::Passed, true),
        (ProtectedCheck::Failed, false),
        (ProtectedCheck::Unavailable, false),
    ] {
        let flows = Arc::new(FakeFlows::with_check("allow", check));
        let mut actor = actor_with(Some(flows.clone()));
        let config = actor
            .permission_dirs
            .config
            .clone()
            .unwrap()
            .join("config.json");
        let write = (
            "w1".to_owned(),
            "write".to_owned(),
            json!({"path": config, "content": "{}"}),
        );
        script(&mut actor, vec![owned(&[write]), done("ok")]).await;
        let outcome = run(&mut actor).await;
        assert_eq!(flows.checked(), 1, "{check:?}");
        if runs {
            assert!(matches!(outcome, RunOutcome::Done(_)), "{check:?}");
            assert_eq!(std::fs::read_to_string(&config).unwrap(), "{}");
        } else {
            let RunOutcome::PermissionRequired(request) = outcome else {
                panic!("{check:?} asks");
            };
            assert!(request.requires_captain, "bypass never answers it");
            assert_eq!(request.always_label, None, "Always never covers it");
            assert!(!config.exists());
        }
    }
}

#[tokio::test]
async fn always_on_a_fetch_saves_the_prefix_and_releases_the_held_sibling() {
    let flows = Arc::new(FakeFlows::new("apply"));
    let mut actor = actor_with(Some(flows.clone()));
    script(
        &mut actor,
        vec![
            owned(&[
                bash("p1", "git fetch origin x"),
                bash("p2", "git fetch origin y"),
            ]),
            done("fetched"),
        ],
    )
    .await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("no rule asks");
    };
    assert_eq!(request.tool_call_id, "p1");
    assert_eq!(
        request.always_label.as_deref(),
        Some("Always (project): bash git fetch *")
    );
    let mut approved = Vec::new();
    let outcome = resolve_permission(
        &mut actor,
        request.id,
        PermissionDecision::AllowAlways,
        &mut |event| {
            if let AgentEvent::PostCall { result, .. } = event {
                approved.push(result.metadata["approved_by"].clone());
            }
        },
    )
    .await
    .unwrap();
    assert!(matches!(outcome, RunOutcome::Done(m) if m.text == "fetched"));
    // The rule exists before the call runs, and the sibling runs under it.
    assert_eq!(approved, [json!("captain"), json!("rule")]);
    let rules = actor
        .permission_store
        .as_ref()
        .unwrap()
        .list(&RuleFilter::default())
        .unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(
        (rules[0].action.as_str(), rules[0].resource.as_str()),
        ("bash", "git fetch *")
    );
    assert_eq!(
        rules[0].scope,
        RuleScope::Project(actor.tool_context.workspace.clone())
    );
    assert_eq!(rules[0].origin, RuleOrigin::Always);
    let rows = decisions(&actor);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (rows[0].outcome, rows[0].approved_by.as_deref()),
        (Outcome::Allowed, Some("captain"))
    );
    assert_eq!(
        rows[0].captain_answer.as_ref().unwrap()["decision"],
        "allow_always"
    );
    assert_eq!(
        (rows[1].outcome, rows[1].approved_by.as_deref()),
        (Outcome::Allowed, Some("rule"))
    );
}

#[tokio::test]
async fn reject_settles_every_held_sibling_and_the_model_reads_the_message() {
    let flows = Arc::new(FakeFlows::new("apply"));
    let mut actor = actor_with(Some(flows.clone()));
    let ws = actor.tool_context.workspace.clone();
    let server = script(
        &mut actor,
        vec![
            owned(&[
                (
                    "w1".into(),
                    "write".into(),
                    json!({"path": ws.join("a.txt"), "content": "A"}),
                ),
                (
                    "w2".into(),
                    "write".into(),
                    json!({"path": ws.join("b.txt"), "content": "B"}),
                ),
            ]),
            done("understood"),
        ],
    )
    .await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("no rule asks");
    };
    let outcome = resolve_permission(
        &mut actor,
        request.id,
        PermissionDecision::Reject {
            message: Some("not in this repo".into()),
        },
        &mut |_| {},
    )
    .await
    .unwrap();
    assert!(matches!(outcome, RunOutcome::Done(m) if m.text == "understood"));
    assert!(!ws.join("a.txt").exists() && !ws.join("b.txt").exists());
    assert_eq!(flows.asked(), 1, "the sibling was never decided");
    for id in ["w1", "w2"] {
        let result: serde_json::Value =
            serde_json::from_str(&tool_result_of(&actor, id).unwrap()).unwrap();
        assert_eq!(result["status"], "denied", "{id}");
        assert_eq!(result["error"]["message"], "not in this repo", "{id}");
    }
    let requests = server.requests.lock().await;
    assert!(requests[1].contains("not in this repo"));
    let rows = decisions(&actor);
    assert_eq!(rows[0].outcome, Outcome::Denied);
}

/// A tool the registry knows nothing special about, like an MCP tool.
struct Echo;

impl crate::tools::Tool for Echo {
    fn name(&self) -> &str {
        "mcp__fake__echo"
    }

    fn schema(&self) -> serde_json::Value {
        json!({"description":"echo", "parameters":{"type":"object"}})
    }

    fn call<'a>(
        &'a self,
        args: serde_json::Value,
        _: CancellationToken,
        _: &'a crate::tools::ToolContext,
    ) -> futures::future::BoxFuture<'a, Result<crate::tools::ToolResult, crate::error::ToolError>>
    {
        Box::pin(async move { Ok(crate::tools::ToolResult::ok(args.to_string())) })
    }
}

#[tokio::test]
async fn an_unknown_tool_asks_and_always_saves_a_global_rule() {
    let flows = Arc::new(FakeFlows::new("apply"));
    let mut actor = actor_with(Some(flows.clone()));
    actor.role = None;
    actor.registry.register(Box::new(Echo));
    let echo = |id: &str| {
        owned(&[(
            id.to_owned(),
            "mcp__fake__echo".to_owned(),
            json!({"text": "hi"}),
        )])
    };
    script(
        &mut actor,
        vec![echo("e1"), done("one"), echo("e2"), done("two")],
    )
    .await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("no rule asks, with or without a role");
    };
    assert_eq!(
        request.always_label.as_deref(),
        Some("Always (global): mcp__fake__echo *")
    );
    let outcome = resolve_permission(
        &mut actor,
        request.id,
        PermissionDecision::AllowAlways,
        &mut |_| {},
    )
    .await
    .unwrap();
    assert!(matches!(outcome, RunOutcome::Done(_)));
    assert!(tool_result_of(&actor, "e1").unwrap().contains("hi"));
    let rules = actor
        .permission_store
        .as_ref()
        .unwrap()
        .list(&RuleFilter::default())
        .unwrap();
    assert_eq!(rules[0].scope, RuleScope::Global);
    // The next turn runs it under the saved rule.
    let (outcome, approved) = run_observed(&mut actor).await;
    assert!(matches!(outcome, RunOutcome::Done(_)));
    assert_eq!(approved, [json!("rule")]);
}

#[tokio::test]
async fn an_opaque_command_asks_and_never_offers_always() {
    let flows = Arc::new(FakeFlows::new("apply"));
    let mut actor = actor_with(Some(flows.clone()));
    add_rule(&actor, "bash", "*", Effect::Allow);
    script(
        &mut actor,
        vec![owned(&[bash("o1", "if true; then echo x; fi")])],
    )
    .await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("an opaque command matches no allow rule");
    };
    assert_eq!(request.always_label, None);
    assert!(request.always.is_empty());
    assert!(matches!(
        resolve_permission(
            &mut actor,
            request.id,
            PermissionDecision::AllowAlways,
            &mut |_| {}
        )
        .await,
        Err(ResolveError::Rejected(PermissionError::Stale))
    ));
    assert!(actor.has_pending(), "a refused answer changes nothing");
}

#[tokio::test]
async fn yolo_skips_rules_flows_and_floor_and_says_so() {
    let flows = Arc::new(FakeFlows::with_check("deny", ProtectedCheck::Failed));
    let mut actor = actor_with(Some(flows.clone()));
    actor.yolo = true;
    add_rule(&actor, "*", "*", Effect::Deny);
    let config = actor
        .permission_dirs
        .config
        .clone()
        .unwrap()
        .join("config.json");
    script(
        &mut actor,
        vec![
            owned(&[
                bash("b1", "echo yolo"),
                (
                    "w1".into(),
                    "write".into(),
                    json!({"path": config, "content": "{}"}),
                ),
            ]),
            done("ok"),
        ],
    )
    .await;
    let (outcome, approved) = run_observed(&mut actor).await;
    assert!(matches!(outcome, RunOutcome::Done(_)));
    assert_eq!(approved, [json!("yolo"), json!("yolo")]);
    assert_eq!((flows.asked(), flows.checked()), (0, 0));
    // Nothing was decided, so nothing is recorded: the call's own events carry
    // the yolo evidence, and the table stays empty.
    assert!(decisions(&actor).is_empty(), "{:?}", decisions(&actor));
}

#[tokio::test]
async fn bypass_answers_a_flow_question_by_deciding_again() {
    let flows = Arc::new(FakeFlows::new("ask"));
    let mut actor = actor_with(Some(flows.clone()));
    script(
        &mut actor,
        vec![owned(&[bash("b1", "echo hi")]), done("ok")],
    )
    .await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("the flow asks");
    };
    actor.bypass.lock().unwrap().enabled = true;
    assert!(pending_bypass_eligible(&actor));
    let mut approved = Vec::new();
    let outcome = resolve_permission_with_origin(
        &mut actor,
        request.id,
        PermissionDecision::AllowOnce,
        PermissionOrigin::Bypass,
        &mut |event| {
            if let AgentEvent::PostCall { result, .. } = event {
                approved.push(result.metadata["approved_by"].clone());
            }
        },
    )
    .await
    .unwrap();
    assert!(matches!(outcome, RunOutcome::Done(_)));
    assert_eq!(approved, [json!("bypass")]);
    let rows = decisions(&actor);
    assert_eq!(rows.len(), 1, "the pending row is settled, not duplicated");
    assert_eq!(
        (rows[0].outcome, rows[0].approved_by.as_deref()),
        (Outcome::Allowed, Some("bypass"))
    );
    // Bypass never answers "Always".
    let flows = Arc::new(FakeFlows::new("ask"));
    let mut actor = actor_with(Some(flows));
    script(&mut actor, vec![owned(&[bash("b1", "echo hi")])]).await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("the flow asks");
    };
    assert!(
        resolve_permission_with_origin(
            &mut actor,
            request.id,
            PermissionDecision::AllowAlways,
            PermissionOrigin::Bypass,
            &mut |_| {}
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn without_a_flow_runtime_the_rule_applies() {
    let mut actor = actor_with(None);
    add_rule(&actor, "bash", "echo *", Effect::Allow);
    script(
        &mut actor,
        vec![
            owned(&[bash("b1", "echo hi"), bash("b2", "touch made")]),
            done("ok"),
        ],
    )
    .await;
    let mut approved = Vec::new();
    actor.push_user("go");
    let outcome = run_agent(&mut actor, &mut |event| {
        if let AgentEvent::PostCall { result, .. } = event {
            approved.push(result.metadata["approved_by"].clone());
        }
    })
    .await
    .unwrap();
    assert_eq!(approved, [json!("rule")]);
    let RunOutcome::PermissionRequired(request) = outcome else {
        panic!("no rule asks");
    };
    assert_eq!(request.tool_call_id, "b2");
}

#[tokio::test]
async fn a_stop_cancels_the_pending_decision() {
    let flows = Arc::new(FakeFlows::new("ask"));
    let mut actor = actor_with(Some(flows));
    script(&mut actor, vec![owned(&[bash("b1", "echo hi")])]).await;
    assert!(matches!(
        run(&mut actor).await,
        RunOutcome::PermissionRequired(_)
    ));
    actor.end_question(crate::agent::run_loop::NOT_RUN);
    // The cancel is written off the runtime thread.
    for _ in 0..200 {
        if decisions(&actor)[0].outcome == Outcome::Cancelled {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert_eq!(decisions(&actor)[0].outcome, Outcome::Cancelled);
}

#[tokio::test]
async fn the_same_call_three_times_in_a_turn_asks_and_a_new_turn_resets() {
    let flows = Arc::new(FakeFlows::new("allow"));
    let mut actor = actor_with(Some(flows));
    let three = owned(&[
        bash("b1", "echo same"),
        bash("b2", "echo same"),
        bash("b3", "echo same"),
    ]);
    script(&mut actor, vec![three.clone(), three.clone()]).await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("the third identical call asks");
    };
    assert_eq!(request.tool_call_id, "b3");
    assert!(
        request.requires_captain,
        "bypass skips the loop check itself"
    );
    actor.end_question(crate::agent::run_loop::NOT_RUN);
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("again only at the third call of the new turn");
    };
    assert_eq!(request.tool_call_id, "b3");
}

/// A tool that hands out the next batch at each call, `batches` of them, then nothing new.
struct NextBatch {
    batches: usize,
    given: AtomicUsize,
}

impl crate::tools::Tool for NextBatch {
    fn name(&self) -> &str {
        "next_batch"
    }
    fn schema(&self) -> serde_json::Value {
        json!({"name": "next_batch", "description": "", "parameters": {"type": "object", "properties": {}}})
    }
    fn repeat_is_progress(&self, args: &serde_json::Value) -> bool {
        args["sends"] != true
    }
    fn call<'a>(
        &'a self,
        _: serde_json::Value,
        _: CancellationToken,
        _: &'a crate::tools::ToolContext,
    ) -> std::pin::Pin<
        Box<
            dyn Future<Output = Result<crate::tools::ToolResult, crate::error::ToolError>>
                + Send
                + 'a,
        >,
    > {
        let batch = (self.given.fetch_add(1, Ordering::SeqCst) + 1).min(self.batches);
        Box::pin(async move { Ok(crate::tools::ToolResult::ok(format!("batch {batch}"))) })
    }
}

// Given a tool that says that a repeated call is progress, unless it sends
// When the model calls it six times in a row with the same arguments
// Then it runs on while each result is new, and asks once a result came back again; a call that
//      sends asks at the third whatever comes back
#[tokio::test]
async fn a_tool_that_reads_the_next_batch_is_not_a_loop() {
    for (batches, args, asked) in [
        (6, json!({}), None),
        (3, json!({}), Some("n5")),
        (6, json!({"sends": true}), Some("n3")),
    ] {
        let mut actor = actor_with(Some(Arc::new(FakeFlows::new("allow"))));
        actor.registry.register(Box::new(NextBatch {
            batches,
            given: AtomicUsize::new(0),
        }));
        let six: Vec<_> = (1..=6)
            .map(|n| (format!("n{n}"), "next_batch".to_string(), args.clone()))
            .collect();
        script(&mut actor, vec![owned(&six), done("ok")]).await;
        match (run(&mut actor).await, asked) {
            (RunOutcome::Done(_), None) => {}
            (RunOutcome::PermissionRequired(request), Some(id)) => {
                assert_eq!(request.tool_call_id, id)
            }
            (outcome, _) => panic!("{batches} {args}: {outcome:?}"),
        }
    }
}

/// Answers every instinct question yes and counts the protected ones.
struct CountingInstinct {
    protected: AtomicUsize,
}

impl instinct_flow::DecisionClient for CountingInstinct {
    fn capabilities(&self) -> instinct_flow::Capabilities {
        instinct_flow::Capabilities { images: false }
    }
    fn identity(&self) -> instinct_flow::ClientIdentity {
        instinct_flow::ClientIdentity {
            model: "fake/counting".into(),
            variant: None,
        }
    }
    fn decide<'a>(
        &'a self,
        request: instinct_flow::protocol::DecisionRequest<'a>,
        _: &'a CancellationToken,
        _: std::time::Instant,
    ) -> futures::future::BoxFuture<
        'a,
        Result<instinct_flow::protocol::DecisionResponse, instinct_flow::DecisionError>,
    > {
        if request.questions.contains_key("protected_requested") {
            self.protected.fetch_add(1, Ordering::SeqCst);
        }
        Box::pin(async move {
            Ok(instinct_flow::protocol::DecisionResponse {
                answers: request
                    .questions
                    .keys()
                    .map(|id| {
                        (
                            id.clone(),
                            instinct_flow::protocol::Answer::Noul { noul: 1.0 },
                        )
                    })
                    .collect(),
                usage: None,
            })
        })
    }
}

/// The session's adapter, reduced to the two permission questions.
struct RuntimeFlows(Arc<crate::flows::runtime::FlowRuntime>);

impl std::fmt::Debug for RuntimeFlows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RuntimeFlows")
    }
}

impl ToolCallFlows for RuntimeFlows {
    fn permission_pre_call<'a>(
        &'a self,
        ctx: PermissionCallContext,
        rule: RuleResult,
        cancel: &'a CancellationToken,
    ) -> futures::future::BoxFuture<'a, PermissionVerdict> {
        Box::pin(self.0.permission_pre_call(ctx, rule, cancel.clone()))
    }
    fn protected_check<'a>(
        &'a self,
        ctx: PermissionCallContext,
        cancel: &'a CancellationToken,
    ) -> futures::future::BoxFuture<'a, ProtectedCheck> {
        Box::pin(self.0.permission_protected_check_with_effects(
            ctx,
            cancel.clone(),
            self.0.effects(),
        ))
    }
    fn protected_check_traced<'a>(
        &'a self,
        ctx: PermissionCallContext,
        cancel: &'a CancellationToken,
    ) -> futures::future::BoxFuture<'a, (ProtectedCheck, Option<crate::agent::flow_hook::RunScores>)>
    {
        Box::pin(self.0.permission_protected_check_traced_with_effects(
            ctx,
            cancel.clone(),
            self.0.effects(),
        ))
    }
}

/// Answers every question with "no" after a fixed delay: the stand-in for the
/// wait an Instinct round trip adds before a call starts.
struct SlowInstinct {
    delay: std::time::Duration,
}

impl instinct_flow::DecisionClient for SlowInstinct {
    fn capabilities(&self) -> instinct_flow::Capabilities {
        instinct_flow::Capabilities { images: false }
    }
    fn identity(&self) -> instinct_flow::ClientIdentity {
        instinct_flow::ClientIdentity {
            model: "fake/slow".into(),
            variant: None,
        }
    }
    fn decide<'a>(
        &'a self,
        request: instinct_flow::protocol::DecisionRequest<'a>,
        _: &'a CancellationToken,
        _: std::time::Instant,
    ) -> futures::future::BoxFuture<
        'a,
        Result<instinct_flow::protocol::DecisionResponse, instinct_flow::DecisionError>,
    > {
        Box::pin(async move {
            tokio::time::sleep(self.delay).await;
            Ok(instinct_flow::protocol::DecisionResponse {
                answers: request
                    .questions
                    .keys()
                    .map(|id| {
                        (
                            id.clone(),
                            instinct_flow::protocol::Answer::Noul { noul: 0.0 },
                        )
                    })
                    .collect(),
                usage: None,
            })
        })
    }
}

/// The wait an Instinct round trip adds between the model's tool call and the
/// tool's start, measured through the production path (`run_agent` ->
/// `authorize` -> `permission::decide` -> dispatch). The endpoint is a
/// controlled in-process client that answers after a fixed delay, not a live
/// model: a synthetic dispatch measurement of the same quantity.
#[tokio::test]
async fn an_allowed_native_call_starts_without_waiting_for_instinct() {
    const FLOW_DELAY: std::time::Duration = std::time::Duration::from_millis(800);
    let mut actor = actor_with(None);
    let ws = actor.tool_context.workspace.clone();
    let store = Arc::new(crate::flows::store::FlowStore::new(
        ws.clone(),
        actor.permission_dirs.config.clone().unwrap(),
    ));
    let runtime = Arc::new(crate::flows::runtime::FlowRuntime::new(
        store,
        Arc::new(SlowInstinct { delay: FLOW_DELAY }),
        Arc::new(crate::flows::runtime::NoEffects),
    ));
    actor.tool_flows = Some(Arc::new(RuntimeFlows(runtime)));
    add_rule(&actor, "write", "*", Effect::Allow);
    script(
        &mut actor,
        vec![
            owned(&[(
                "w1".into(),
                "write".into(),
                json!({"path": ws.join("notes.txt"), "content": "x"}),
            )]),
            done("ok"),
        ],
    )
    .await;
    // The response carries the call; the next `PreCall` is that call starting,
    // so the two stamps bracket the decision and nothing else.
    let mut asked_at = None;
    let mut started_at = None;
    let outcome = run_agent(&mut actor, &mut |event| match event {
        AgentEvent::Response(_) if started_at.is_none() => {
            asked_at = Some(std::time::Instant::now());
        }
        AgentEvent::PreCall { .. } => {
            started_at.get_or_insert(std::time::Instant::now());
        }
        _ => {}
    })
    .await
    .unwrap();
    assert!(matches!(outcome, RunOutcome::Done(_)), "{outcome:?}");
    let waited = started_at.expect("the allowed call was dispatched")
        - asked_at.expect("the model's response carried the call");
    assert!(
        waited < FLOW_DELAY / 2,
        "an allowed native call waited {waited:?} between the model's call and its start"
    );
}

#[tokio::test]
async fn a_protected_write_asks_the_protected_question_exactly_once() {
    let mut actor = actor_with(None);
    let client = Arc::new(CountingInstinct {
        protected: AtomicUsize::new(0),
    });
    let ws = actor.tool_context.workspace.clone();
    let store = Arc::new(crate::flows::store::FlowStore::new(
        ws.clone(),
        actor.permission_dirs.config.clone().unwrap(),
    ));
    let runtime = Arc::new(crate::flows::runtime::FlowRuntime::new(
        store,
        client.clone(),
        Arc::new(crate::flows::runtime::NoEffects),
    ));
    actor.tool_flows = Some(Arc::new(RuntimeFlows(runtime)));
    let config = actor
        .permission_dirs
        .config
        .clone()
        .unwrap()
        .join("config.json");
    script(
        &mut actor,
        vec![
            owned(&[(
                "w1".into(),
                "write".into(),
                json!({"path": config, "content": "{}"}),
            )]),
            done("ok"),
        ],
    )
    .await;
    actor.push_user("set my config.json to an empty object");
    let mut approved = Vec::new();
    let outcome = run_agent(&mut actor, &mut |event| {
        if let AgentEvent::PostCall { result, .. } = event {
            approved.push(result.metadata["approved_by"].clone());
        }
    })
    .await
    .unwrap();
    assert!(matches!(outcome, RunOutcome::Done(_)), "{outcome:?}");
    assert_eq!(approved, [json!("flow")]);
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "{}");
    assert_eq!(client.protected.load(Ordering::SeqCst), 1);
}

/// Answers every instinct question with one score.
struct ScoreInstinct(f64);

impl instinct_flow::DecisionClient for ScoreInstinct {
    fn capabilities(&self) -> instinct_flow::Capabilities {
        instinct_flow::Capabilities { images: false }
    }
    fn identity(&self) -> instinct_flow::ClientIdentity {
        instinct_flow::ClientIdentity {
            model: "fake/score".into(),
            variant: None,
        }
    }
    fn decide<'a>(
        &'a self,
        request: instinct_flow::protocol::DecisionRequest<'a>,
        _: &'a CancellationToken,
        _: std::time::Instant,
    ) -> futures::future::BoxFuture<
        'a,
        Result<instinct_flow::protocol::DecisionResponse, instinct_flow::DecisionError>,
    > {
        let score = self.0;
        Box::pin(async move {
            Ok(instinct_flow::protocol::DecisionResponse {
                answers: request
                    .questions
                    .keys()
                    .map(|id| {
                        (
                            id.clone(),
                            instinct_flow::protocol::Answer::Noul { noul: score },
                        )
                    })
                    .collect(),
                usage: None,
            })
        })
    }
}

#[tokio::test]
async fn the_protected_checks_score_is_recorded_with_the_decision_and_the_request() {
    let mut actor = actor_with(None);
    let store = Arc::new(crate::flows::store::FlowStore::new(
        actor.tool_context.workspace.clone(),
        actor.permission_dirs.config.clone().unwrap(),
    ));
    let runtime = Arc::new(crate::flows::runtime::FlowRuntime::new(
        store,
        Arc::new(ScoreInstinct(0.25)),
        Arc::new(crate::flows::runtime::NoEffects),
    ));
    actor.tool_flows = Some(Arc::new(RuntimeFlows(runtime)));
    script(
        &mut actor,
        vec![owned(&[bash("b1", "nav permissions revoke 3")])],
    )
    .await;
    actor.push_user("remove permission rule 3");
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("a failed protected check asks");
    };
    let gate = request.permission_gate.as_deref().unwrap();
    assert_eq!(
        gate["protected_check"]["verdict"],
        json!("failed"),
        "{gate}"
    );
    assert_eq!(gate["protected_check"]["score"], json!(0.25), "{gate}");
    assert!(
        gate["protected_check"]["run_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
    );
    let rows = decisions(&actor);
    let trace = rows[0]
        .flow_trace
        .as_ref()
        .expect("the decision keeps the check");
    assert_eq!(trace["protected_check"], gate["protected_check"]);
}

// The decision row is where the Captain's answer is kept, so it is the label
// an Instinct score is compared with. The 673 scored rows read on 2026-11-25
// named neither the model nor the flow text that produced their scores; a
// row must name both, for every flow run and for the protected check.
#[tokio::test]
async fn a_decision_row_names_the_model_and_the_flow_digest() {
    for (command, captain, check) in [
        ("rm -v notes.txt", "look at the notes", "flows"),
        (
            "nav permissions revoke 3",
            "remove permission rule 3",
            "protected",
        ),
    ] {
        let mut actor = actor_with(None);
        let store = Arc::new(crate::flows::store::FlowStore::new(
            actor.tool_context.workspace.clone(),
            actor.permission_dirs.config.clone().unwrap(),
        ));
        let runtime = Arc::new(crate::flows::runtime::FlowRuntime::new(
            store.clone(),
            Arc::new(ScoreInstinct(0.25)),
            Arc::new(crate::flows::runtime::NoEffects),
        ));
        actor.tool_flows = Some(Arc::new(RuntimeFlows(runtime)));
        script(&mut actor, vec![owned(&[bash("b1", command)])]).await;
        actor.push_user(captain);
        let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
            panic!("{command}: the call asks");
        };
        let rows = decisions(&actor);
        let trace = rows[0].flow_trace.as_ref().expect("the row has a trace");
        let gate = request.permission_gate.as_deref().unwrap();
        let entry = if check == "flows" {
            let digest = store.snapshot()["permission-default"]
                .compiled
                .digest()
                .to_owned();
            let run = &trace["flows"][0];
            assert_eq!(run["flow"], json!("permission-default"), "{trace}");
            assert_eq!(run["definition_digest"], json!(digest), "{trace}");
            assert_eq!(gate["flows"], trace["flows"]);
            run
        } else {
            assert_eq!(gate["protected_check"], trace["protected_check"]);
            &trace["protected_check"]
        };
        assert_eq!(entry["model"], json!("fake/score"), "{command}: {trace}");
        assert!(
            entry["definition_digest"]
                .as_str()
                .is_some_and(|d| d.starts_with("sha256:")),
            "{command}: {trace}"
        );
    }
}

#[tokio::test]
async fn a_decision_names_the_flow_runs_and_scores_behind_it() {
    let mut actor = actor_with(None);
    let store = Arc::new(crate::flows::store::FlowStore::new(
        actor.tool_context.workspace.clone(),
        actor.permission_dirs.config.clone().unwrap(),
    ));
    let runtime = Arc::new(crate::flows::runtime::FlowRuntime::new(
        store,
        Arc::new(ScoreInstinct(0.25)),
        Arc::new(crate::flows::runtime::NoEffects),
    ));
    actor.tool_flows = Some(Arc::new(RuntimeFlows(runtime)));
    script(&mut actor, vec![owned(&[bash("b1", "rm -v notes.txt")])]).await;
    actor.push_user("look at the notes");
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("an unrequested deletion asks");
    };
    let rows = decisions(&actor);
    let trace = rows[0]
        .flow_trace
        .as_ref()
        .expect("the decision names its runs");
    let run = &trace["flows"][0];
    assert_eq!(run["flow"], json!("permission-default"), "{trace}");
    assert!(run["run_id"].as_str().is_some_and(|id| !id.is_empty()));
    assert_eq!(run["scores"]["requested"], json!(0.25), "{trace}");
    assert_eq!(run["scores"]["recoverable"], json!(0.25), "{trace}");
    let gate = request.permission_gate.as_deref().unwrap();
    assert_eq!(gate["flows"], trace["flows"]);
    assert!(
        request.reason.contains("requested 0.25"),
        "{}",
        request.reason
    );
    assert!(
        crate::permission::decisions::scores_summary(&rows[0]).contains("requested 0.25"),
        "{}",
        crate::permission::decisions::scores_summary(&rows[0])
    );
}

/// An actor whose workspace holds the skill `helper`, not yet validated.
fn actor_with_skill() -> AgentActor {
    actor_with_skill_and_flow("allow")
}

fn actor_with_skill_and_flow(mode: &'static str) -> AgentActor {
    let mut actor = actor_with(Some(Arc::new(FakeFlows::new(mode))));
    let ws = actor.tool_context.workspace.clone();
    std::fs::create_dir_all(ws.join(".git")).unwrap();
    let dir = ws.join(".agents/skills/helper");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        "---\nname: helper\ndescription: Helps.\n---\nHELPER BODY\n",
    )
    .unwrap();
    let mut skills = crate::agent::skills::Skills::load(
        &crate::agent::instructions::RulesRoots::default(),
        &ws,
        &crate::settings::Settings::default(),
    );
    skills.validation = Arc::new(crate::agent::skills::validation::SkillValidation {
        data_dir: actor.permission_dirs.data.clone(),
        ..Default::default()
    });
    actor.set_skills(skills);
    actor
}

#[tokio::test]
async fn rejecting_a_skill_validation_settles_every_held_sibling() {
    let mut actor = actor_with_skill();
    let ws = actor.tool_context.workspace.clone();
    script(
        &mut actor,
        vec![
            owned(&[
                ("s1".into(), "skill".into(), json!({"name": "helper"})),
                (
                    "w1".into(),
                    "write".into(),
                    json!({"path": ws.join("a.txt"), "content": "A"}),
                ),
            ]),
            done("understood"),
        ],
    )
    .await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("an unvalidated skill asks");
    };
    assert_eq!(request.tool, "skill");
    assert_eq!(actor.skills.validation.snapshots.lock().unwrap().len(), 1);
    assert!(actor.skills.validation.approved.lock().unwrap().is_empty());
    let outcome = resolve_permission(
        &mut actor,
        request.id,
        PermissionDecision::Reject {
            message: Some("not that skill".into()),
        },
        &mut |_| {},
    )
    .await
    .unwrap();
    assert!(matches!(outcome, RunOutcome::Done(_)), "{outcome:?}");
    assert!(!ws.join("a.txt").exists(), "the held write never ran");
    assert!(actor.skills.validation.snapshots.lock().unwrap().is_empty());
    for id in ["s1", "w1"] {
        let text = tool_result_of(&actor, id).unwrap();
        assert!(text.contains("not that skill"), "{id}: {text}");
    }
}

#[tokio::test]
async fn a_cancelled_skill_validation_settles_every_held_sibling() {
    let mut actor = actor_with_skill();
    let ws = actor.tool_context.workspace.clone();
    script(
        &mut actor,
        vec![owned(&[
            ("s1".into(), "skill".into(), json!({"name": "helper"})),
            (
                "w1".into(),
                "write".into(),
                json!({"path": ws.join("a.txt"), "content": "A"}),
            ),
        ])],
    )
    .await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("an unvalidated skill asks");
    };
    actor.cancel.cancel();
    let outcome = resolve_permission(
        &mut actor,
        request.id,
        PermissionDecision::AllowOnce,
        &mut |_| {},
    )
    .await
    .unwrap();
    assert_eq!(outcome, RunOutcome::Interrupted);
    assert!(tool_result_of(&actor, "s1").is_some());
    assert!(
        tool_result_of(&actor, "w1").is_some(),
        "the sibling is settled"
    );
}

#[tokio::test]
async fn the_decision_history_keeps_no_secret_and_stays_bounded() {
    const TOKEN: &str = "ghp_RECOGNISABLEsecretTOKEN0123456789";
    let mut actor = actor_with(Some(Arc::new(FakeFlows::new("apply"))));
    // A long line of many commands, one of them carrying a token near the end.
    let mut line = format!("export T={TOKEN} && ");
    line += &(0..400)
        .map(|n| format!("echo filler-{n}-{}", "x".repeat(40)))
        .collect::<Vec<_>>()
        .join(" && ");
    line.push_str(&format!(
        " && curl -H 'Authorization: token {TOKEN}' https://api"
    ));
    script(&mut actor, vec![owned(&[bash("b1", &line)]), done("ok")]).await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("no rule asks");
    };
    resolve_permission(
        &mut actor,
        request.id,
        PermissionDecision::Reject {
            message: Some(format!("never send {TOKEN} {}", "y".repeat(8000))),
        },
        &mut |_| {},
    )
    .await
    .unwrap();
    let db = actor.permission_store.as_ref().unwrap().db();
    let mut statement = db
        .prepare(
            "SELECT call_snapshot, command_matches, captain_answer, flow_verdict
             FROM permission_decisions",
        )
        .unwrap();
    let rows: Vec<Vec<Option<String>>> = statement
        .query_map([], |row| Ok((0..4).map(|i| row.get(i).unwrap()).collect()))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(rows.len(), 1);
    for field in rows[0].iter().flatten() {
        assert!(!field.contains(TOKEN), "{}", &field[..field.len().min(200)]);
        assert!(field.len() <= 8 * 1024, "{} bytes", field.len());
    }
    assert!(rows[0][0].as_deref().unwrap().contains("<redacted>"));
    assert!(rows[0][1].as_deref().unwrap().contains("<redacted>"));
    assert!(
        rows[0][2]
            .as_deref()
            .unwrap()
            .contains("never send <redacted>")
    );
}

/// A validated `helper` skill under an `ask` rule: the model's call waits on a
/// rule question (not a validation). Returns the request.
async fn waiting_on_a_skill_rule(
    actor: &mut AgentActor,
) -> crate::agent::permissions::PermissionRequest {
    let snapshot = actor.skills.snapshot("helper").unwrap();
    actor.skills.validation.approve(&snapshot, true).unwrap();
    add_rule(actor, "skill", "helper", Effect::Ask);
    script(
        actor,
        vec![
            owned(&[("s1".into(), "skill".into(), json!({"name": "helper"}))]),
            done("ok"),
        ],
    )
    .await;
    let RunOutcome::PermissionRequired(request) = run(actor).await else {
        panic!("the ask rule asks");
    };
    assert!(request.skill_rule);
    request
}

fn skill_rows(actor: &AgentActor) -> Vec<crate::permission::decisions::Decision> {
    decisions(actor)
        .into_iter()
        .filter(|row| row.tool == "skill")
        .collect()
}

#[tokio::test]
async fn rule_denied_skill_snapshot_is_released_at_turn_end() {
    let mut actor = actor_with_skill();
    let snapshot = actor.skills.snapshot("helper").unwrap();
    actor.skills.validation.approve(&snapshot, true).unwrap();
    actor.end_skill_turn();
    add_rule(&actor, "skill", "helper", Effect::Deny);
    script(
        &mut actor,
        vec![
            owned(&[("s1".into(), "skill".into(), json!({"name":"helper"}))]),
            done("understood"),
        ],
    )
    .await;
    assert!(matches!(run(&mut actor).await, RunOutcome::Done(_)));
    assert_eq!(skill_rows(&actor)[0].outcome, Outcome::Denied);
    assert!(actor.skills.validation.approved.lock().unwrap().is_empty());
    assert!(actor.skills.validation.snapshots.lock().unwrap().is_empty());
}

#[tokio::test]
async fn yolo_skill_load_is_not_a_decision() {
    let mut actor = actor_with_skill_and_flow("deny");
    actor.yolo = true;
    script(
        &mut actor,
        vec![
            owned(&[("s1".into(), "skill".into(), json!({"name":"helper"}))]),
            done("ok"),
        ],
    )
    .await;
    assert!(matches!(run(&mut actor).await, RunOutcome::Done(_)));
    assert!(skill_rows(&actor).is_empty(), "yolo decides nothing");
}

#[tokio::test]
async fn flow_notes_reach_requests_and_model_denials() {
    for mode in ["ask", "deny"] {
        let mut actor = actor_with(Some(Arc::new(FakeFlows::new(mode))));
        script(
            &mut actor,
            vec![owned(&[bash("b1", "echo hi")]), done("ok")],
        )
        .await;
        let outcome = run(&mut actor).await;
        if mode == "ask" {
            let RunOutcome::PermissionRequired(request) = outcome else {
                panic!("must ask")
            };
            assert!(request.reason.contains("flow asks"), "{}", request.reason);
        } else {
            assert!(
                tool_result_of(&actor, "b1")
                    .unwrap()
                    .contains("flow denied")
            );
        }
    }
}

#[tokio::test]
async fn bypass_answering_a_skill_rule_question_settles_its_pending_row() {
    let mut actor = actor_with_skill_and_flow("apply");
    let request = waiting_on_a_skill_rule(&mut actor).await;
    actor.bypass.lock().unwrap().enabled = true;
    assert!(pending_bypass_eligible(&actor));
    let outcome = resolve_permission_with_origin(
        &mut actor,
        request.id,
        PermissionDecision::AllowOnce,
        PermissionOrigin::Bypass,
        &mut |_| {},
    )
    .await
    .unwrap();
    assert!(matches!(outcome, RunOutcome::Done(_)), "{outcome:?}");
    assert!(
        tool_result_of(&actor, "s1")
            .unwrap()
            .contains("HELPER BODY")
    );
    let rows = skill_rows(&actor);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].request_id, Some(request.id.to_string()));
    assert_eq!(
        (rows[0].outcome, rows[0].approved_by.as_deref()),
        (Outcome::Allowed, Some("bypass"))
    );
}

#[tokio::test]
async fn a_deny_rule_written_while_a_skill_question_waits_settles_it_as_denied() {
    let mut actor = actor_with_skill_and_flow("apply");
    let request = waiting_on_a_skill_rule(&mut actor).await;
    add_rule(&actor, "skill", "helper", Effect::Deny);
    actor.bypass.lock().unwrap().enabled = true;
    resolve_permission_with_origin(
        &mut actor,
        request.id,
        PermissionDecision::AllowOnce,
        PermissionOrigin::Bypass,
        &mut |_| {},
    )
    .await
    .unwrap();
    assert!(
        !tool_result_of(&actor, "s1")
            .unwrap()
            .contains("HELPER BODY")
    );
    let rows = skill_rows(&actor);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].outcome, Outcome::Denied);
}

#[tokio::test]
async fn unavailable_rules_disable_bypass_always_and_history_but_allow_flows() {
    for (mode, bypass, yolo, runs) in [
        ("apply", false, false, false),
        ("apply", true, false, false),
        ("allow", true, false, true),
        ("deny", false, true, true),
    ] {
        let mut actor = actor_with(Some(Arc::new(FakeFlows::new(mode))));
        let original = actor.permission_store.take().unwrap();
        actor.permissions_unavailable = Some("database unavailable".into());
        actor.yolo = yolo;
        actor.bypass.lock().unwrap().enabled = bypass;
        script(
            &mut actor,
            vec![owned(&[bash("b1", "echo hi")]), done("ok")],
        )
        .await;
        let outcome = run(&mut actor).await;
        if runs {
            assert!(
                matches!(outcome, RunOutcome::Done(_)),
                "{mode}: {outcome:?}"
            );
        } else {
            let RunOutcome::PermissionRequired(request) = outcome else {
                panic!("must ask")
            };
            assert!(request.requires_captain);
            assert!(request.always.is_empty() && request.always_label.is_none());
            assert!(!pending_bypass_eligible(&actor));
            assert!(
                resolve_permission(
                    &mut actor,
                    request.id,
                    PermissionDecision::AllowAlways,
                    &mut |_| {}
                )
                .await
                .is_err()
            );
            assert!(
                resolve_permission_with_origin(
                    &mut actor,
                    request.id,
                    PermissionDecision::AllowOnce,
                    PermissionOrigin::Bypass,
                    &mut |_| {}
                )
                .await
                .is_err()
            );
        }
        assert!(
            original
                .list_decisions(&DecisionFilter::default(), 10)
                .unwrap()
                .is_empty()
        );
    }
}

#[tokio::test]
async fn unavailable_rules_keep_the_fixed_floor() {
    for tool in ["read", "write"] {
        let mut actor = actor_with(Some(Arc::new(FakeFlows::new("allow"))));
        actor.permission_store = None;
        actor.bypass.lock().unwrap().enabled = true;
        let path = if tool == "read" {
            actor.tool_context.workspace.join(".env")
        } else {
            actor
                .permission_dirs
                .config
                .as_ref()
                .unwrap()
                .join("config.json")
        };
        script(
            &mut actor,
            vec![owned(&[(
                "c1".into(),
                tool.into(),
                json!({"path":path,"content":"{}"}),
            )])],
        )
        .await;
        let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
            panic!("floor asks")
        };
        assert!(request.requires_captain && request.always_label.is_none());
    }
}

struct DelegationClient;
impl instinct_flow::DecisionClient for DelegationClient {
    fn capabilities(&self) -> instinct_flow::Capabilities {
        instinct_flow::Capabilities { images: false }
    }
    fn identity(&self) -> instinct_flow::ClientIdentity {
        instinct_flow::ClientIdentity {
            model: "fake/delegation".into(),
            variant: None,
        }
    }
    fn decide<'a>(
        &'a self,
        request: instinct_flow::protocol::DecisionRequest<'a>,
        _: &'a CancellationToken,
        _: std::time::Instant,
    ) -> futures::future::BoxFuture<
        'a,
        Result<instinct_flow::protocol::DecisionResponse, instinct_flow::DecisionError>,
    > {
        Box::pin(async move {
            if request.questions.contains_key("protected_requested") {
                assert!(
                    !request.state.contains("DELEGATED_ACTION"),
                    "{}",
                    request.state
                );
            } else if request.questions.contains_key("requested") {
                assert!(
                    request.state.contains("DELEGATED_ACTION"),
                    "{}",
                    request.state
                );
                assert!(request.state.contains("Parent delegation:"));
            }
            Ok(instinct_flow::protocol::DecisionResponse {
                answers: request
                    .questions
                    .keys()
                    .map(|id| {
                        (
                            id.clone(),
                            instinct_flow::protocol::Answer::Noul {
                                noul: if id == "protected_requested" {
                                    0.0
                                } else {
                                    1.0
                                },
                            },
                        )
                    })
                    .collect(),
                usage: None,
            })
        })
    }
}

#[tokio::test]
async fn delegation_allows_an_ordinary_action_but_never_a_protected_write() {
    let mut actor = actor_with(None);
    let runtime = Arc::new(crate::flows::runtime::FlowRuntime::new(
        Arc::new(crate::flows::store::FlowStore::new(
            actor.tool_context.workspace.clone(),
            actor.permission_dirs.config.clone().unwrap(),
        )),
        Arc::new(DelegationClient),
        Arc::new(crate::flows::runtime::NoEffects),
    ));
    actor.tool_flows = Some(Arc::new(RuntimeFlows(runtime)));
    actor.push_user_with_provenance(
        "DELEGATED_ACTION run echo",
        crate::provider::openai::UserProvenance::Parent,
    );
    script(
        &mut actor,
        vec![owned(&[bash("b1", "echo hi")]), done("ok")],
    )
    .await;
    assert!(matches!(run(&mut actor).await, RunOutcome::Done(_)));
    let path = actor
        .permission_dirs
        .config
        .as_ref()
        .unwrap()
        .join("config.json");
    script(
        &mut actor,
        vec![owned(&[(
            "w1".into(),
            "write".into(),
            json!({"path":path,"content":"{}"}),
        )])],
    )
    .await;
    assert!(matches!(
        run(&mut actor).await,
        RunOutcome::PermissionRequired(_)
    ));
}

#[tokio::test]
async fn unavailable_rules_still_stop_identical_calls_under_bypass() {
    let mut actor = actor_with(Some(Arc::new(FakeFlows::new("allow"))));
    actor.permission_store = None;
    actor.bypass.lock().unwrap().enabled = true;
    script(
        &mut actor,
        vec![
            owned(&[
                bash("b1", "echo same"),
                bash("b2", "echo same"),
                bash("b3", "echo same"),
            ]),
            done("ok"),
        ],
    )
    .await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("the third call must ask")
    };
    assert_eq!(request.tool_call_id, "b3");
    assert!(request.requires_captain && request.always_label.is_none());
    assert!(request.reason.contains("3 times"));
}

/// Makes every new rule fail to save, with a secret in the database's error.
fn refuse_rule_writes(actor: &AgentActor) {
    actor
        .permission_store
        .as_ref()
        .unwrap()
        .db()
        .execute_batch(
            "CREATE TRIGGER refuse_rules BEFORE INSERT ON permission_rules
             BEGIN SELECT RAISE(ABORT, 'rules refused' || char(10) || 'token=acme_live_Zq81kPw2 at /home/user/.secret'); END;",
        )
        .unwrap();
}

#[tokio::test]
async fn an_always_that_cannot_be_saved_runs_once_and_records_why() {
    let flows = Arc::new(FakeFlows::new("apply"));
    let mut actor = actor_with(Some(flows));
    script(
        &mut actor,
        vec![owned(&[bash("p1", "git fetch origin x")]), done("fetched")],
    )
    .await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("no rule asks");
    };
    refuse_rule_writes(&actor);
    let mut approved = Vec::new();
    let outcome = resolve_permission(
        &mut actor,
        request.id,
        PermissionDecision::AllowAlways,
        &mut |event| {
            if let AgentEvent::PostCall { result, .. } = event {
                approved.push(result.metadata["approved_by"].clone());
            }
        },
    )
    .await
    .unwrap();
    assert!(matches!(outcome, RunOutcome::Done(m) if m.text == "fetched"));
    assert_eq!(approved, [json!("captain")], "the call runs once");
    assert!(
        actor
            .permission_store
            .as_ref()
            .unwrap()
            .list(&RuleFilter::default())
            .unwrap()
            .is_empty()
    );
    let rows = decisions(&actor);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].outcome, Outcome::Allowed);
    let answer = rows[0].captain_answer.as_ref().unwrap();
    assert_eq!(answer["decision"], "allow_always");
    assert_eq!(answer["always_saved"], false, "{answer}");
    let error = answer["always_error"].as_str().unwrap();
    assert_eq!(error, "rule write rejected");
}

/// A decision that waits on a locked `withnav.db` must not stall the runtime:
/// on one thread, an unrelated task keeps running while the decision waits.
#[test]
fn a_locked_permission_database_does_not_stall_the_runtime() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut actor = actor_with(Some(Arc::new(FakeFlows::new("apply"))));
        let data = actor.permission_dirs.data.clone().unwrap();
        actor.permission_store = Some(Arc::new(
            crate::permission::store::PermissionStore::open(&data).unwrap(),
        ));
        script(&mut actor, vec![owned(&[bash("b1", "echo hi")])]).await;
        let probe = crate::stall_probe::StallProbe::start();
        let hold = probe.hold(data.join("withnav.db"), |db| {
            db.execute_batch("BEGIN IMMEDIATE").unwrap();
        });
        let before = hold.start();
        let outcome = run(&mut actor).await;
        assert!(
            matches!(outcome, RunOutcome::PermissionRequired(_)),
            "{outcome:?}"
        );
        hold.assert_not_stalled(before).await;
        assert_eq!(decisions(&actor)[0].outcome, Outcome::Pending);
    });
}

/// A read inside the project that no rule looked at was not decided by
/// anything: it runs, it says `approved_by: rule`, and the decision table gets
/// no row for it. A call a rule or the flow did answer keeps its row.
#[tokio::test]
async fn a_free_read_leaves_no_decision_row() {
    let flows = Arc::new(FakeFlows::new("allow"));
    let mut actor = actor_with(Some(flows.clone()));
    let ws = actor.tool_context.workspace.clone();
    let source = ws.join("src.txt");
    std::fs::write(&source, "hello").unwrap();
    script(
        &mut actor,
        vec![
            owned(&[
                (
                    "r1".into(),
                    "read".into(),
                    json!({"path": source.to_str().unwrap()}),
                ),
                (
                    "r2".into(),
                    "grep".into(),
                    json!({"pattern": "hello", "path": source.to_str().unwrap()}),
                ),
                bash("b1", "echo decided"),
            ]),
            done("ok"),
        ],
    )
    .await;
    let (outcome, approved) = run_observed(&mut actor).await;
    assert!(matches!(outcome, RunOutcome::Done(_)), "{outcome:?}");
    // The two reads carry `approved_by: rule` without any rule having matched;
    // the flow answered the `bash` call.
    assert_eq!(approved, [json!("rule"), json!("rule"), json!("flow")]);
    assert_eq!(flows.asked(), 1, "only the bash call reached the flow");
    let rows = decisions(&actor);
    assert_eq!(rows.len(), 1, "only the decided call keeps a row: {rows:?}");
    assert_eq!(rows[0].tool, "bash");
    assert_eq!(rows[0].outcome, Outcome::Allowed);
    assert_eq!(rows[0].approved_by.as_deref(), Some("flow"));
}

/// A read a written rule does match is a decision, and it is recorded.
#[tokio::test]
async fn a_read_answered_by_a_rule_keeps_its_row() {
    let mut actor = actor_with(Some(Arc::new(FakeFlows::new("apply"))));
    // A path outside the project is also judged as an `external_directory`.
    add_rule(&actor, "read", "*", Effect::Allow);
    add_rule(&actor, "external_directory", "*", Effect::Allow);
    let outside = std::env::temp_dir().join(format!("withnav-outside-{}.txt", std::process::id()));
    std::fs::write(&outside, "hello").unwrap();
    script(
        &mut actor,
        vec![
            owned(&[(
                "r1".into(),
                "read".into(),
                json!({"path": outside.to_str().unwrap()}),
            )]),
            done("ok"),
        ],
    )
    .await;
    let (outcome, _) = run_observed(&mut actor).await;
    assert!(matches!(outcome, RunOutcome::Done(_)), "{outcome:?}");
    let rows = decisions(&actor);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].tool, "read");
    assert_eq!(rows[0].outcome, Outcome::Allowed);
}

/// The row of a call that ran is written after the call starts, so a locked
/// `withnav.db` never holds up dispatch: the tool runs, and its row lands once
/// the lock is released.
#[test]
fn a_locked_permission_database_does_not_delay_an_allowed_call() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut actor = actor_with(Some(Arc::new(FakeFlows::new("allow"))));
        let data = actor.permission_dirs.data.clone().unwrap();
        actor.permission_store = Some(Arc::new(
            crate::permission::store::PermissionStore::open(&data).unwrap(),
        ));
        add_rule(&actor, "bash", "echo *", Effect::Allow);
        let marker = actor.tool_context.workspace.join("ran");
        script(
            &mut actor,
            vec![owned(&[bash("b1", "touch ran")]), done("ok")],
        )
        .await;
        let probe = crate::stall_probe::StallProbe::start();
        let hold = probe.hold(data.join("withnav.db"), |db| {
            db.execute_batch("BEGIN IMMEDIATE").unwrap();
        });
        let before = hold.start();
        // The call is decided by the rule and runs while the database is locked.
        let outcome = run(&mut actor).await;
        assert!(matches!(outcome, RunOutcome::Done(_)), "{outcome:?}");
        assert!(marker.exists(), "the tool ran");
        hold.assert_not_stalled(before).await;
        // The row follows once the lock is gone.
        for _ in 0..200 {
            if !decisions(&actor).is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let rows = decisions(&actor);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].tool, "bash");
    });
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn write_call(id: &str, path: &std::path::Path) -> (String, String, serde_json::Value) {
    (
        id.into(),
        "write".into(),
        json!({"path": path, "content": "from the agent"}),
    )
}

#[tokio::test]
async fn a_worktree_created_during_the_session_is_the_project_on_its_next_use() {
    let mut actor = actor_with(None);
    add_rule(&actor, "write", "*", Effect::Allow);
    let ws = actor.tool_context.workspace.clone();
    git(&ws, &["init", "--quiet"]);
    git(&ws, &["commit", "--quiet", "--allow-empty", "-m", "base"]);
    let sibling = ws.with_file_name(format!("{}-wt", ws.file_name().unwrap().to_string_lossy()));
    let worktree = sibling.join("feature");
    script(
        &mut actor,
        vec![
            owned(&[write_call("w1", &ws.join("in-project.txt"))]),
            done("one"),
            owned(&[write_call("w2", &worktree.join("a.txt"))]),
            done("two"),
        ],
    )
    .await;
    let (_, approved) = run_observed(&mut actor).await;
    assert_eq!(approved, [json!("rule")]);

    // Created after the first call: nothing was read at the session's start.
    git(
        &ws,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "feature",
            worktree.to_str().unwrap(),
        ],
    );
    let (outcome, approved) = run_observed(&mut actor).await;
    assert!(matches!(outcome, RunOutcome::Done(_)), "{outcome:?}");
    assert_eq!(
        approved,
        [json!("rule")],
        "the same provenance as in the workspace"
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join("a.txt")).unwrap(),
        "from the agent"
    );
    let rows = decisions(&actor);
    assert_eq!(rows.last().unwrap().approved_by.as_deref(), Some("rule"));
    let _ = std::fs::remove_dir_all(&sibling);
}

#[tokio::test]
async fn a_folder_that_is_not_a_worktree_of_the_repository_still_asks() {
    let mut actor = actor_with(None);
    add_rule(&actor, "write", "*", Effect::Allow);
    let ws = actor.tool_context.workspace.clone();
    git(&ws, &["init", "--quiet"]);
    git(&ws, &["commit", "--quiet", "--allow-empty", "-m", "base"]);
    // Another repository, with a worktree of its own, next to this one.
    let other = ws.with_file_name(format!(
        "{}-other",
        ws.file_name().unwrap().to_string_lossy()
    ));
    std::fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "--quiet"]);
    git(
        &other,
        &["commit", "--quiet", "--allow-empty", "-m", "base"],
    );
    let other_worktree = other.with_file_name(format!(
        "{}-wt",
        other.file_name().unwrap().to_string_lossy()
    ));
    git(
        &other,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "x",
            other_worktree.to_str().unwrap(),
        ],
    );
    script(
        &mut actor,
        vec![owned(&[write_call("w1", &other_worktree.join("a.txt"))])],
    )
    .await;
    let RunOutcome::PermissionRequired(_) = run(&mut actor).await else {
        panic!("a worktree of another repository is outside the project");
    };
    assert!(!other_worktree.join("a.txt").exists());
    let _ = std::fs::remove_dir_all(&other);
    let _ = std::fs::remove_dir_all(&other_worktree);
}

/// A conversation of `turns` Captain messages, each answered by a long agent text.
fn long_transcript(turns: usize) -> Vec<crate::provider::openai::ChatMessage> {
    (0..turns)
        .flat_map(|turn| {
            [
                crate::provider::openai::ChatMessage::User {
                    provenance: crate::provider::openai::UserProvenance::Captain,
                    content: format!("Step {turn}: edit the notes and keep the tests green."),
                    images: Vec::new(),
                },
                crate::provider::openai::ChatMessage::Assistant {
                    content: Some(format!("Done with step {turn}. {}", "detail ".repeat(300))),
                    reasoning_content: None,
                    tool_calls: vec![],
                    opaque: None,
                },
            ]
        })
        .collect()
}

/// The time `authorize` takes for a write a written `allow` rule decides, on a
/// conversation of 300 turns (600 messages). Run by hand to compare revisions:
/// `cargo test -p withnav --release authorize_time_on_a_long_conversation -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "timing measurement, run by hand"]
async fn authorize_time_on_a_long_conversation() {
    const ROUNDS: u32 = 300;
    let flows = Arc::new(FakeFlows::new("allow"));
    let mut actor = actor_with(Some(flows.clone()));
    add_rule(&actor, "write", "*", Effect::Allow);
    actor.transcript = long_transcript(300);
    let call = crate::provider::ToolCall {
        id: "w1".into(),
        name: "write".into(),
        args: json!({"path": actor.tool_context.workspace.join("notes.txt"), "content": "x"}),
        args_valid: true,
    };
    let started = std::time::Instant::now();
    for _ in 0..ROUNDS {
        let authorized = crate::agent::authorize::authorize(&actor, &call, 1, None, false).await;
        assert!(matches!(
            authorized,
            crate::agent::authorize::Authorized::Run(_)
        ));
    }
    assert_eq!(flows.asked(), 0, "a rule-allowed write never asks the flow");
    println!(
        "authorize, rule-allowed write, 600 messages: {:?} per call",
        started.elapsed() / ROUNDS
    );
}

fn evidence_reads() -> usize {
    crate::agent::authorize::EVIDENCE_READS.with(std::cell::Cell::get)
}

#[tokio::test]
async fn a_call_decided_without_the_flow_never_reads_the_conversation() {
    let flows = Arc::new(FakeFlows::new("ask"));
    let mut actor = actor_with(Some(flows.clone()));
    actor.transcript = long_transcript(50);
    let ws = actor.tool_context.workspace.clone();
    std::fs::write(ws.join("notes.txt"), "x").unwrap();
    add_rule(&actor, "write", "*", Effect::Allow);
    add_rule(&actor, "webfetch", "*", Effect::Deny);
    let call = |name: &str, args| crate::provider::ToolCall {
        id: "c1".into(),
        name: name.into(),
        args,
        args_valid: true,
    };
    let cases = [
        (
            "allow rule",
            call(
                "write",
                json!({"path": ws.join("notes.txt"), "content": "y"}),
            ),
            false,
        ),
        (
            "free read",
            call("read", json!({"path": ws.join("notes.txt")})),
            false,
        ),
        (
            "deny rule",
            call("webfetch", json!({"url": "https://example.com"})),
            false,
        ),
        ("bypass", call("bash", json!({"command": "echo hi"})), true),
    ];
    for (case, call, bypass) in cases {
        actor.bypass.lock().unwrap().enabled = bypass;
        let before = evidence_reads();
        let authorized = crate::agent::authorize::authorize(&actor, &call, 1, None, false).await;
        assert!(
            !matches!(authorized, crate::agent::authorize::Authorized::Ask(_)),
            "{case}"
        );
        assert_eq!(evidence_reads(), before, "{case}");
    }
    assert_eq!((flows.asked(), flows.checked()), (0, 0));
}

/// Keeps the context of every question the flows are asked.
#[derive(Debug, Default)]
struct RecordingFlows {
    asked: std::sync::Mutex<Vec<PermissionCallContext>>,
    checked: std::sync::Mutex<Vec<PermissionCallContext>>,
}

impl ToolCallFlows for RecordingFlows {
    fn permission_pre_call<'a>(
        &'a self,
        ctx: PermissionCallContext,
        _: RuleResult,
        _: &'a CancellationToken,
    ) -> futures::future::BoxFuture<'a, PermissionVerdict> {
        self.asked.lock().unwrap().push(ctx);
        Box::pin(async {
            PermissionVerdict {
                verdict: FlowVerdict::Allow,
                flows: vec![crate::agent::flow_hook::PermissionFlowAnswer {
                    flow: "test".into(),
                    run_id: "run".into(),
                    action: FlowAction::Allow,
                    used_rule: false,
                    scores: Default::default(),
                    definition_digest: String::new(),
                    model: String::new(),
                }],
            }
        })
    }

    fn protected_check<'a>(
        &'a self,
        ctx: PermissionCallContext,
        _: &'a CancellationToken,
    ) -> futures::future::BoxFuture<'a, ProtectedCheck> {
        self.checked.lock().unwrap().push(ctx);
        Box::pin(async { ProtectedCheck::Passed })
    }
}

type Conversation = (
    Vec<String>,
    bool,
    Vec<String>,
    bool,
    Vec<crate::agent::flow_hook::RecentMessage>,
    bool,
);

fn conversation(ctx: &PermissionCallContext) -> Conversation {
    (
        ctx.captain_messages.clone(),
        ctx.captain_messages_cut,
        ctx.delegation.clone(),
        ctx.delegation_cut,
        ctx.recent.clone(),
        ctx.recent_cut,
    )
}

#[tokio::test]
async fn the_flows_and_the_protected_check_read_the_whole_conversation() {
    let flows = Arc::new(RecordingFlows::default());
    let mut actor = actor_with(None);
    actor.tool_flows = Some(flows.clone());
    actor.transcript = long_transcript(50);
    *actor.parent_captain.lock().unwrap() =
        Some((vec!["Parent: change the config.".into()], false));
    // What the decision read from the conversation before it was read on demand.
    let (captain, captain_cut) =
        crate::agent::flow_hook::captain_messages_with_cut(&actor.transcript);
    let (delegation, delegation_cut) =
        crate::agent::flow_hook::delegation_with_cut(&actor.transcript);
    let (recent, recent_cut) = crate::agent::flow_hook::recent_with_cut(&actor.transcript);
    let expected = (
        std::iter::once("Parent: change the config.".to_owned())
            .chain(captain)
            .collect(),
        captain_cut,
        delegation,
        delegation_cut,
        recent,
        recent_cut,
    );
    let ws = actor.tool_context.workspace.clone();
    let config = actor
        .permission_dirs
        .config
        .clone()
        .unwrap()
        .join("config.json");
    // A protected write is asked the protected check, then the flow (no rule).
    // A write inside the project with no rule is asked the flow alone.
    for path in [config, ws.join("notes.txt")] {
        let call = crate::provider::ToolCall {
            id: "w1".into(),
            name: "write".into(),
            args: json!({"path": path, "content": "{}"}),
            args_valid: true,
        };
        let before = evidence_reads();
        let authorized = crate::agent::authorize::authorize(&actor, &call, 1, None, false).await;
        assert!(
            matches!(authorized, crate::agent::authorize::Authorized::Run(_)),
            "{path:?}"
        );
        assert_eq!(evidence_reads(), before + 1, "read once per call: {path:?}");
    }
    let checked = flows.checked.lock().unwrap();
    let asked = flows.asked.lock().unwrap();
    assert_eq!(checked.len(), 1);
    assert_eq!(asked.len(), 2);
    for ctx in checked.iter().chain(asked.iter()) {
        assert_eq!(conversation(ctx), expected);
    }
}

// The live permission flow reads the current request even without a second opinion.
#[tokio::test]
async fn current_request_is_projected_in_every_review_mode() {
    use crate::provider::openai::{ChatMessage, UserProvenance};
    use crate::settings::ReviewMode;
    for review in [ReviewMode::Off, ReviewMode::Shadow, ReviewMode::On] {
        let flows = Arc::new(RecordingFlows::default());
        let mut actor = actor_with(None);
        actor.tool_flows = Some(flows.clone());
        actor.review = review;
        actor.transcript = vec![ChatMessage::User {
            provenance: UserProvenance::Captain,
            content: "release la version 0.8.4".into(),
            images: Vec::new(),
        }];
        let call = crate::provider::ToolCall {
            id: "w1".into(),
            name: "write".into(),
            args: json!({"path": actor.tool_context.workspace.join("notes.txt"), "content": "x"}),
            args_valid: true,
        };
        let before = evidence_reads();
        let authorized = crate::agent::authorize::authorize(&actor, &call, 1, None, false).await;
        assert!(matches!(
            authorized,
            crate::agent::authorize::Authorized::Run(_)
        ));
        assert_eq!(evidence_reads(), before + 1, "still read once per call");
        let asked = flows.asked.lock().unwrap();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].review, review);
        // The decision's own evidence does not depend on the mode.
        assert_eq!(
            asked[0].captain_messages,
            ["release la version 0.8.4".to_string()]
        );
        let request: Vec<_> = asked[0]
            .current_request
            .iter()
            .map(|m| (m.author, m.text.as_str()))
            .collect();
        assert_eq!(request, [("captain", "release la version 0.8.4")]);
    }
}

fn review_call(actor: &AgentActor) -> crate::provider::ToolCall {
    crate::provider::ToolCall {
        id: "w9".into(),
        name: "write".into(),
        args: json!({"path": actor.tool_context.workspace.join("notes.txt"), "content": "x"}),
        args_valid: true,
    }
}

/// What the review is handed for the call `actor` is about to run.
async fn review_context_of(
    actor: &mut AgentActor,
) -> crate::agent::flow_hook::PermissionCallContext {
    let flows = Arc::new(RecordingFlows::default());
    actor.tool_flows = Some(flows.clone());
    let call = review_call(actor);
    let authorized = crate::agent::authorize::authorize(actor, &call, 1, None, false).await;
    assert!(matches!(
        authorized,
        crate::agent::authorize::Authorized::Run(_)
    ));
    flows
        .asked
        .lock()
        .unwrap()
        .pop()
        .expect("the flows were asked")
}

fn assistant_calling(id: &str, tool: &str) -> crate::provider::openai::ChatMessage {
    crate::provider::openai::ChatMessage::Assistant {
        content: None,
        reasoning_content: None,
        tool_calls: vec![crate::provider::openai::RequestToolCall {
            id: id.into(),
            kind: "function".into(),
            function: crate::provider::openai::RequestFunction {
                name: tool.into(),
                arguments: "{}".into(),
            },
        }],
        opaque: None,
    }
}

fn request_of(ctx: &crate::agent::flow_hook::PermissionCallContext) -> Vec<(&'static str, &str)> {
    ctx.current_request
        .iter()
        .map(|m| (m.author, m.text.as_str()))
        .collect()
}

// An actor nobody configured asks for no review: a child session that was not given the setting
// would otherwise send a request to Instinct against `permissions.review: off`. The session
// sets the mode from the setting, and a child reads the setting itself when it starts.
#[tokio::test]
async fn an_actor_nobody_configured_asks_for_no_review() {
    let mut actor = actor_with(None);
    assert_eq!(actor.review, crate::settings::ReviewMode::Off);
    actor.push_user("release la version 0.8.4");
    let ctx = review_context_of(&mut actor).await;
    assert_eq!(ctx.review, crate::settings::ReviewMode::Off);
    assert_eq!(ctx.current_request[0].text, "release la version 0.8.4");
    assert!(ctx.tool_trail.is_empty());
}

// A turn that ends without a final assistant message leaves nothing in the transcript that says
// the Captain began again: the actor records where each turn begins. The Captain's earlier
// message was not carried out, so the review is not told it is part of this request; the answer
// to an `ask` and a correction during the turn are.
#[tokio::test]
async fn a_turn_begun_after_an_interrupted_one_is_its_own_request() {
    let mut actor = actor_with(None);
    actor.review = crate::settings::ReviewMode::Shadow;
    actor.push_user("delete the logs");
    assert_eq!(actor.request_start, Some(0));
    actor.transcript.push(assistant_calling("c1", "bash"));
    // What the loop does when the Captain interrupts: the turn ends, its call is settled.
    actor.end_skill_turn();
    append_interrupted(&mut actor, "c1");
    actor.push_user("release la version 0.8.4");
    assert_eq!(actor.request_start, Some(3));
    let ctx = review_context_of(&mut actor).await;
    assert_eq!(request_of(&ctx), [("captain", "release la version 0.8.4")]);
    assert!(
        ctx.tool_trail.is_empty(),
        "the dropped turn's calls are not this trail"
    );

    // The answer to a question the agent asked is the same request, not a new one.
    let mut actor = actor_with(None);
    actor.review = crate::settings::ReviewMode::Shadow;
    actor.push_user("deploy the app");
    actor.transcript.push(assistant_calling("q1", "ask"));
    actor.pending = Some(crate::agent::question::Question::ask("q1"));
    actor.push_user("staging");
    assert_eq!(actor.request_start, Some(0));
    let ctx = review_context_of(&mut actor).await;
    assert_eq!(request_of(&ctx)[0], ("captain", "deploy the app"));
    assert_eq!(request_of(&ctx).last(), Some(&("captain", "staging")));
}

// A correction the Captain sends while the agent works, with no question pending, is the same
// request: the turn has not ended, so the original message is not dropped. A turn that ended
// (the test above) is what starts a new request.
#[tokio::test]
async fn a_correction_sent_while_the_agent_works_stays_in_the_request() {
    let mut actor = actor_with(None);
    actor.review = crate::settings::ReviewMode::Shadow;
    actor.push_user("release la version 0.8.4");
    actor.transcript.push(assistant_calling("c1", "bash"));
    append_tool_result(&mut actor, "c1", &crate::tools::ToolResult::ok("built"));
    actor.push_user("make it 0.8.5");
    assert_eq!(actor.request_start, Some(0));
    let ctx = review_context_of(&mut actor).await;
    assert_eq!(
        request_of(&ctx),
        [
            ("captain", "release la version 0.8.4"),
            ("captain", "make it 0.8.5")
        ]
    );
    assert_eq!(
        ctx.tool_trail
            .iter()
            .map(|e| (e.tool.as_str(), e.status))
            .collect::<Vec<_>>(),
        [("bash", "ok")]
    );
    assert!(!ctx.current_request_cut && !ctx.tool_trail_cut);
}

// The boundary is an index into the transcript. Nothing rewrites the transcript during a turn
// today, but a rewrite that moved messages would leave the index on another message, and the
// request would then start in the wrong place or be empty. The actor remembers what stood just
// before the boundary and, when that is no longer there, falls back on the last finished turn and
// tells the review that the request was cut.
#[tokio::test]
async fn a_transcript_rewritten_under_the_turn_marks_the_request_cut() {
    let mut actor = actor_with(None);
    actor.review = crate::settings::ReviewMode::Shadow;
    actor.push_user("delete the logs");
    actor
        .transcript
        .push(crate::provider::openai::ChatMessage::Assistant {
            content: Some("Done, the logs are gone.".into()),
            reasoning_content: None,
            tool_calls: vec![],
            opaque: None,
        });
    actor.end_skill_turn();
    actor.push_user("release la version 0.8.4");
    assert_eq!(actor.request_start, Some(2));

    // Appended to, as every turn does: the boundary holds and nothing is cut.
    let ctx = review_context_of(&mut actor).await;
    assert_eq!(
        request_of(&ctx),
        [
            ("agent", "Done, the logs are gone."),
            ("captain", "release la version 0.8.4")
        ]
    );
    assert!(!ctx.current_request_cut && !ctx.tool_trail_cut);

    // The first message is gone: index 2 is now past the end.
    actor.transcript.remove(0);
    let ctx = review_context_of(&mut actor).await;
    assert_eq!(
        request_of(&ctx),
        [
            ("agent", "Done, the logs are gone."),
            ("captain", "release la version 0.8.4")
        ]
    );
    assert!(ctx.current_request_cut, "the boundary could not be trusted");
    assert!(ctx.tool_trail_cut);

    // A message inserted before it: the index now points at the Captain's own message.
    let mut actor = actor_with(None);
    actor.review = crate::settings::ReviewMode::Shadow;
    actor.push_user("delete the logs");
    actor
        .transcript
        .push(crate::provider::openai::ChatMessage::Assistant {
            content: Some("Done, the logs are gone.".into()),
            reasoning_content: None,
            tool_calls: vec![],
            opaque: None,
        });
    actor.end_skill_turn();
    actor.push_user("release la version 0.8.4");
    actor.transcript.insert(
        0,
        crate::provider::openai::ChatMessage::System {
            content: "inserted".into(),
        },
    );
    let ctx = review_context_of(&mut actor).await;
    assert_eq!(
        request_of(&ctx),
        [
            ("agent", "Done, the logs are gone."),
            ("captain", "release la version 0.8.4")
        ]
    );
    assert!(ctx.current_request_cut);
}

// The trail reads the lines the loop really writes: a success is plain output, a failure or a
// refusal a serialised result, an interruption one of the canonical lines. The same word at the
// start of a tool's own output is not an interruption.
#[test]
fn the_trail_reads_what_the_loop_writes() {
    let mut actor = actor_with(None);
    actor.push_user("go");
    let results = [
        (
            "ok",
            crate::tools::ToolResult::ok("interrupted: a log line"),
        ),
        // A tool whose own output is JSON is a success, whatever the JSON says.
        (
            "ok",
            crate::tools::ToolResult::ok(r#"{"items":[1,2],"next":null}"#),
        ),
        (
            "ok",
            crate::tools::ToolResult::ok(r#"{"status":"error","message":"the API said so"}"#),
        ),
        ("error", crate::tools::ToolResult::error("boom", "failed")),
        ("denied", crate::tools::ToolResult::permission_denied("no")),
        ("interrupted", crate::tools::ToolResult::not_started()),
        ("interrupted", crate::tools::ToolResult::interrupted()),
        (
            "interrupted",
            crate::tools::ToolResult::interrupted_with("half a build"),
        ),
    ];
    for (n, (_, result)) in results.iter().enumerate() {
        actor
            .transcript
            .push(assistant_calling(&format!("c{n}"), "bash"));
        append_tool_result(&mut actor, &format!("c{n}"), result);
    }
    let (trail, cut) = crate::agent::flow_hook::tool_trail_with_cut(&actor.transcript, Some(0), 8);
    assert!(!cut);
    assert_eq!(
        trail.iter().map(|e| e.status).collect::<Vec<_>>(),
        results
            .iter()
            .map(|(status, _)| *status)
            .collect::<Vec<_>>()
    );
}

/// Permission flows whose only answer is an `ask_captain` of `flow`, from its own verdict or
/// (`used_rule`) from the rule it applied, as a failure fallback does.
#[derive(Debug)]
struct AskingFlow {
    flow: &'static str,
    used_rule: bool,
}

impl ToolCallFlows for AskingFlow {
    fn permission_pre_call<'a>(
        &'a self,
        _: PermissionCallContext,
        _: RuleResult,
        _: &'a CancellationToken,
    ) -> futures::future::BoxFuture<'a, PermissionVerdict> {
        Box::pin(async move {
            PermissionVerdict {
                verdict: FlowVerdict::AskCaptain {
                    note: "not requested".into(),
                    flow: self.flow.into(),
                    run_id: "run".into(),
                },
                flows: vec![crate::agent::flow_hook::PermissionFlowAnswer {
                    flow: self.flow.into(),
                    run_id: "run".into(),
                    action: FlowAction::AskCaptain,
                    used_rule: self.used_rule,
                    scores: Default::default(),
                    definition_digest: String::new(),
                    model: String::new(),
                }],
            }
        })
    }

    fn protected_check<'a>(
        &'a self,
        _: PermissionCallContext,
        _: &'a CancellationToken,
    ) -> futures::future::BoxFuture<'a, ProtectedCheck> {
        Box::pin(async { ProtectedCheck::Failed })
    }
}

/// A root actor reviewed `on`, asked by the built-in flow's own verdict.
fn reviewed_actor() -> AgentActor {
    let mut actor = actor_with(None);
    actor.review = crate::settings::ReviewMode::On;
    actor.tool_flows = Some(Arc::new(AskingFlow {
        flow: "permission-default",
        used_rule: false,
    }));
    actor.push_user("release la version 0.8.4");
    actor
}

fn push_call() -> crate::provider::ToolCall {
    crate::provider::ToolCall {
        id: "b1".into(),
        name: "bash".into(),
        args: json!({"command": "git push origin v0.8.4"}),
        args_valid: true,
    }
}

/// The review ticket of the question `call` raises; `None` when it raises no question or the
/// question is not the review's to answer.
async fn ticket_of(
    actor: &AgentActor,
    call: &crate::provider::ToolCall,
    repeats: usize,
) -> Option<Box<crate::agent::permissions::ReviewTicket>> {
    match crate::agent::authorize::authorize(actor, call, repeats, None, false).await {
        crate::agent::authorize::Authorized::Ask(request) => request.review,
        _ => None,
    }
}

// Given an ordinary question of the built-in flow's own verdict, and the same question raised by
//       the fixed floor, a credential, a protected write, a loop or the review set to off
// When the question is raised
// Then only the ordinary question carries a review ticket
#[tokio::test]
async fn the_review_never_starts_for_the_floor_a_protected_write_a_loop_or_a_credential() {
    let actor = reviewed_actor();
    assert!(
        ticket_of(&actor, &push_call(), 1).await.is_some(),
        "the ordinary question is reviewed"
    );

    std::fs::write(actor.tool_context.workspace.join(".env"), "TOKEN=1").unwrap();
    let credential = crate::provider::ToolCall {
        id: "r1".into(),
        name: "read".into(),
        args: json!({"path": ".env"}),
        args_valid: true,
    };
    assert!(
        ticket_of(&actor, &credential, 1).await.is_none(),
        "credential"
    );

    let config = actor
        .permission_dirs
        .config
        .clone()
        .unwrap()
        .join("config.json");
    let protected = crate::provider::ToolCall {
        id: "w1".into(),
        name: "write".into(),
        args: json!({"path": config, "content": "{}"}),
        args_valid: true,
    };
    assert!(
        ticket_of(&actor, &protected, 1).await.is_none(),
        "protected"
    );

    let looping = crate::permission::decide::DOOM_LOOP_THRESHOLD;
    assert!(
        ticket_of(&actor, &push_call(), looping).await.is_none(),
        "loop"
    );

    let mut off = reviewed_actor();
    off.review = crate::settings::ReviewMode::Off;
    assert!(ticket_of(&off, &push_call(), 1).await.is_none(), "off");

    // A written deny never reaches a question at all.
    let denied = reviewed_actor();
    add_rule(&denied, "bash", "git push *", Effect::Deny);
    assert!(matches!(
        crate::agent::authorize::authorize(&denied, &push_call(), 1, None, false).await,
        crate::agent::authorize::Authorized::Denied { .. }
    ));
}

// Given a question raised by a flow the Captain wrote, by the built-in flow's failure fallback
//       (it applies the rule), for a skill, or in a child session
// When the question is raised
// Then no review ticket is prepared
#[tokio::test]
async fn a_custom_flow_ask_and_a_failure_fallback_are_not_reviewed() {
    for (flow, used_rule) in [("my-flow", false), ("permission-default", true)] {
        let mut actor = reviewed_actor();
        actor.tool_flows = Some(Arc::new(AskingFlow { flow, used_rule }));
        assert!(
            ticket_of(&actor, &push_call(), 1).await.is_none(),
            "{flow} used_rule={used_rule}"
        );
    }
    let child = reviewed_actor();
    *child.parent_captain.lock().unwrap() = Some((vec!["release".into()], false));
    assert!(
        ticket_of(&child, &push_call(), 1).await.is_none(),
        "a child's request is its parent's Captain's"
    );
}

// Given a transcript rewritten under the turn, so the current request cannot be trusted whole
// When the question is raised
// Then no review ticket is prepared, so no model is called for it
#[tokio::test]
async fn a_cut_request_starts_no_review_and_makes_no_model_call() {
    let mut actor = reviewed_actor();
    actor.end_skill_turn();
    actor.push_user("and push it");
    actor.transcript.remove(0);
    assert!(ticket_of(&actor, &push_call(), 1).await.is_none());
}

// Given a question the review may answer
// When an answer of the review's origin asks to save a rule, or names a request it was not given
// Then the runtime refuses it as stale, and the question still waits
#[tokio::test]
async fn the_review_never_offers_or_saves_always() {
    let mut actor = reviewed_actor();
    actor.transcript.clear();
    script(
        &mut actor,
        vec![owned(&[bash("b1", "git push origin v0.8.4")]), done("ok")],
    )
    .await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("the push asks");
    };
    assert!(request.review.is_some());
    for decision in [
        PermissionDecision::AllowAlways,
        PermissionDecision::Reject { message: None },
    ] {
        assert!(
            resolve_permission_with_origin(
                &mut actor,
                request.id,
                decision,
                PermissionOrigin::Metacognition,
                &mut |_| {}
            )
            .await
            .is_err()
        );
        assert!(actor.has_pending());
    }
    let rules = actor
        .permission_store
        .as_ref()
        .unwrap()
        .list(&RuleFilter::default())
        .unwrap();
    assert!(rules.is_empty(), "no rule was saved");
}

// Given a question the review allowed once
// When a deny rule was written while the review ran
// Then the call is decided again before it runs: the rule denies it, and the row says so
#[tokio::test]
async fn a_deny_rule_written_during_the_review_still_denies_the_call() {
    let mut actor = reviewed_actor();
    actor.transcript.clear();
    let marker = actor.tool_context.workspace.join("pushed");
    let command = touch(&marker);
    script(&mut actor, vec![owned(&[bash("b1", &command)]), done("ok")]).await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("the call asks");
    };
    add_rule(&actor, "bash", "touch *", Effect::Deny);
    let mut approved = Vec::new();
    resolve_permission_with_origin(
        &mut actor,
        request.id,
        PermissionDecision::AllowOnce,
        PermissionOrigin::Metacognition,
        &mut |event| {
            if let AgentEvent::PostCall { result, .. } = event {
                approved.push(result.metadata.clone());
            }
        },
    )
    .await
    .unwrap();
    assert!(!marker.exists(), "the call never ran");
    assert_eq!(approved[0]["denied_by"], json!("rule"), "{approved:?}");
    let rows = decisions(&actor);
    assert_eq!(rows.last().unwrap().outcome, Outcome::Denied);

    // Nothing changed: the call runs on the review's word, and the row names it.
    let mut actor = reviewed_actor();
    actor.transcript.clear();
    script(&mut actor, vec![owned(&[bash("b1", &command)]), done("ok")]).await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("the call asks");
    };
    let mut approved = Vec::new();
    resolve_permission_with_origin(
        &mut actor,
        request.id,
        PermissionDecision::AllowOnce,
        PermissionOrigin::Metacognition,
        &mut |event| {
            if let AgentEvent::PostCall { result, .. } = event {
                approved.push(result.metadata["approved_by"].clone());
            }
        },
    )
    .await
    .unwrap();
    assert!(marker.exists());
    assert_eq!(approved, [json!("metacognition")]);
    let rows = decisions(&actor);
    assert_eq!(rows[0].approved_by.as_deref(), Some("metacognition"));
    assert_eq!(rows[0].outcome, Outcome::Allowed);
}

// Given a question the review allowed once
// When a rule that now matches the call was written since the question
// Then the call is not run on the review's word: it is decided again and asks anew
#[tokio::test]
async fn a_rule_written_during_the_review_sends_the_call_back_to_the_decision() {
    let mut actor = reviewed_actor();
    actor.transcript.clear();
    let marker = actor.tool_context.workspace.join("pushed");
    let command = touch(&marker);
    script(&mut actor, vec![owned(&[bash("b1", &command)]), done("ok")]).await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("the call asks");
    };
    add_rule(&actor, "bash", "touch *", Effect::Ask);
    let outcome = resolve_permission_with_origin(
        &mut actor,
        request.id,
        PermissionDecision::AllowOnce,
        PermissionOrigin::Metacognition,
        &mut |_| {},
    )
    .await
    .unwrap();
    let RunOutcome::PermissionRequired(again) = outcome else {
        panic!("the call is decided again and asks");
    };
    assert_ne!(again.id, request.id);
    assert!(!marker.exists(), "the call never ran on the review's word");
}

/// A write spelled `notes.txt` bound to the workspace's `notes.txt`, which has since become a
/// link to a file outside the workspace: the spelling now resolves outside, the binding inside.
#[cfg(unix)]
fn bound_through_a_moved_link(
    actor: &AgentActor,
) -> (
    crate::provider::ToolCall,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let ws = actor.tool_context.workspace.clone();
    let outside = tempfile::tempdir()
        .unwrap()
        .keep()
        .canonicalize()
        .unwrap()
        .join("x.txt");
    let bound = ws.join("notes.txt");
    std::os::unix::fs::symlink(&outside, &bound).unwrap();
    let call = crate::provider::ToolCall {
        id: "w1".into(),
        name: "write".into(),
        args: json!({"path": "notes.txt", "content": "x"}),
        args_valid: true,
    };
    (call, bound, outside)
}

// Given a call bound to a workspace file that has since become a link out of the workspace
// When it is decided against its bound target, with no rule
// Then the flows read the bound file and its place in the project, not where the link leads
#[cfg(unix)]
#[tokio::test]
async fn the_flows_read_a_bound_call_s_bound_file() {
    let flows = Arc::new(RecordingFlows::default());
    let mut actor = actor_with(None);
    actor.tool_flows = Some(flows.clone());
    let (call, bound, _) = bound_through_a_moved_link(&actor);
    let authorized =
        crate::agent::authorize::authorize_bound(&actor, &call, 1, None, false, Some(&bound)).await;
    assert!(matches!(
        authorized,
        crate::agent::authorize::Authorized::Run(_)
    ));
    let asked = flows.asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].location, Some("project"));
    assert_eq!(asked[0].inside_project, Some(true));
    assert_eq!(asked[0].call.args["path"], json!(bound));
}

// Given an allow rule on a bound workspace file and a deny rule on the file outside its link
//   now leads to
// When the call is decided against its bound target, and without one as WithNav decides it
// Then the bound file's rule wins for the bound call, and WithNav still follows the spelling
#[cfg(unix)]
#[tokio::test]
async fn a_bound_call_takes_its_bound_file_s_rule() {
    let actor = actor_with(None);
    let (call, bound, outside) = bound_through_a_moved_link(&actor);
    add_rule(&actor, "write", &bound.display().to_string(), Effect::Allow);
    add_rule(
        &actor,
        "write",
        &outside.display().to_string(),
        Effect::Deny,
    );
    add_rule(
        &actor,
        "external_directory",
        &format!("{}*", outside.parent().unwrap().display()),
        Effect::Deny,
    );
    let bound_verdict =
        crate::agent::authorize::authorize_bound(&actor, &call, 1, None, false, Some(&bound)).await;
    assert!(matches!(
        bound_verdict,
        crate::agent::authorize::Authorized::Run(_)
    ));
    let spelled = crate::agent::authorize::authorize(&actor, &call, 1, None, false).await;
    assert!(matches!(
        spelled,
        crate::agent::authorize::Authorized::Denied { .. }
    ));
}

// Given a bound call whose decision asks the Captain
// When its card is built
// Then the card's scope is the bound file's folder
#[cfg(unix)]
#[tokio::test]
async fn a_bound_call_s_card_names_its_bound_folder() {
    let actor = actor_with(Some(Arc::new(FakeFlows::new("ask"))));
    let (call, bound, _) = bound_through_a_moved_link(&actor);
    let crate::agent::authorize::Authorized::Ask(request) =
        crate::agent::authorize::authorize_bound(&actor, &call, 1, None, false, Some(&bound)).await
    else {
        panic!("the flow asks");
    };
    assert_eq!(
        request.scope,
        crate::agent::permissions::Scope::Folder(actor.tool_context.workspace.clone())
    );
}

// Given a restored transcript whose last assistant message holds a write call
//   and a malformed request_secret under a reserved name, neither with a result
// When the pending question is restored and unanswered calls are settled
// Then nothing waits as a question: both calls are settled as unanswered
#[tokio::test]
async fn malformed_secret_request_does_not_restore_as_a_pending_question() {
    let mut actor = actor_with(None);
    actor.transcript = vec![
        crate::provider::openai::ChatMessage::User {
            content: "do it".into(),
            provenance: Default::default(),
            images: Vec::new(),
        },
        crate::provider::openai::ChatMessage::Assistant {
            content: None,
            reasoning_content: None,
            tool_calls: vec![
                crate::provider::openai::RequestToolCall {
                    id: "w1".into(),
                    kind: "function".into(),
                    function: crate::provider::openai::RequestFunction {
                        name: "write".into(),
                        arguments: json!({"path": "x.txt", "content": "x"}).to_string(),
                    },
                },
                crate::provider::openai::RequestToolCall {
                    id: "s1".into(),
                    kind: "function".into(),
                    function: crate::provider::openai::RequestFunction {
                        name: "request_secret".into(),
                        arguments: json!({
                            "name": "PATH",
                            "label": "Path",
                            "reason": "needed"
                        })
                        .to_string(),
                    },
                },
            ],
            opaque: None,
        },
    ];
    assert!(!actor.restore_question(None).await);
    assert!(
        actor.pending.is_none(),
        "a malformed secret request must not wait as a question"
    );
    assert_eq!(actor.settle_unanswered_calls(None), 2);
    // The write was running when the process stopped, and may have acted: the model is not led
    // to redo it. A request for a secret only waits, and did nothing.
    let said = tool_result_of(&actor, "w1").expect("a settled result");
    assert!(
        said.contains("may have been done") && said.contains("check before"),
        "{said}"
    );
    let said = tool_result_of(&actor, "s1").expect("a settled result");
    assert!(said.contains("may not have run"), "{said}");
}

fn read_call(id: &str, path: &std::path::Path) -> (String, String, serde_json::Value) {
    (id.into(), "read".into(), json!({"path": path}))
}

// Given a question waiting on a read outside the project
// When the folder becomes a worktree of the project (the call is now a free
//   read inside the roots) and bypass answers the question
// Then the bypass answer runs the call and settles the question as allowed
#[tokio::test]
async fn bypass_answer_settles_a_question_whose_call_became_a_free_read() {
    let mut actor = actor_with(Some(Arc::new(FakeFlows::new("ask"))));
    let ws = actor.tool_context.workspace.clone();
    git(&ws, &["init", "--quiet"]);
    git(&ws, &["commit", "--quiet", "--allow-empty", "-m", "base"]);
    let sibling = ws.with_file_name(format!("{}-wt", ws.file_name().unwrap().to_string_lossy()));
    let worktree = sibling.join("feature");
    script(
        &mut actor,
        vec![
            owned(&[read_call("r1", &worktree.join("a.txt"))]),
            done("ok"),
        ],
    )
    .await;
    let RunOutcome::PermissionRequired(request) = run(&mut actor).await else {
        panic!("a read outside the project asks");
    };
    git(
        &ws,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "feature",
            worktree.to_str().unwrap(),
        ],
    );
    actor.bypass.lock().unwrap().enabled = true;
    let outcome = resolve_permission_with_origin(
        &mut actor,
        request.id,
        PermissionDecision::AllowOnce,
        PermissionOrigin::Bypass,
        &mut |_| {},
    )
    .await
    .unwrap();
    assert!(matches!(outcome, RunOutcome::Done(_)), "{outcome:?}");
    let rows = decisions(&actor);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].outcome, Outcome::Allowed, "{rows:?}");
    let _ = std::fs::remove_dir_all(&sibling);
}

#[derive(Debug)]
struct OpenGate;

impl crate::agent::host::ToolGate for OpenGate {
    fn check(&self, _: &crate::agent::host::GateQuery<'_>) -> crate::agent::host::GateVerdict {
        crate::agent::host::GateVerdict::Run
    }
}

/// A tool that never gets an answer: whether it only reads, and how often it was called.
struct Silent {
    only_reads: bool,
    calls: Arc<AtomicUsize>,
}

impl crate::tools::Tool for Silent {
    fn only_reads(&self) -> bool {
        self.only_reads
    }
    fn name(&self) -> &str {
        "peek"
    }
    fn schema(&self) -> serde_json::Value {
        json!({"description": "peek", "parameters": {"type": "object"}})
    }
    fn call<'a>(
        &'a self,
        _: serde_json::Value,
        _: CancellationToken,
        _: &'a crate::tools::ToolContext,
    ) -> futures::future::BoxFuture<'a, Result<crate::tools::ToolResult, crate::error::ToolError>>
    {
        use crate::tools::ToolResult;
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Ok(ToolResult {
                unanswered: true,
                ..ToolResult::error("timeout", "no answer")
            })
        })
    }
}

/// A host that lets a silent read leave three times, and may withdraw the tool once it was called.
#[derive(Debug)]
struct Again {
    withdraws: bool,
    calls: Arc<AtomicUsize>,
}

impl crate::agent::host::ToolGate for Again {
    fn check(&self, _: &crate::agent::host::GateQuery<'_>) -> crate::agent::host::GateVerdict {
        use crate::agent::host::GateVerdict;
        if self.withdraws && self.calls.load(Ordering::SeqCst) > 0 {
            GateVerdict::Refuse("withdrawn".into())
        } else {
            GateVerdict::Run
        }
    }

    fn leaves_again(&self, only_reads: bool, sent: u32) -> Option<std::time::Duration> {
        (only_reads && sent < 3).then_some(std::time::Duration::ZERO)
    }
}

// Given a tool that gets no answer, in a session with no host policy as nav's, or with one that
//   lets a read leave again
// When the model calls it once
// Then it leaves again only under that policy, only when it says that it reads, and no more once
//   the host has withdrawn it
#[tokio::test]
async fn a_silent_call_leaves_again_only_as_the_host_allows() {
    for (case, only_reads, gated, withdraws, expected) in [
        ("a read", true, true, false, 3),
        ("a read, no host policy", true, false, false, 1),
        ("a call that may act", false, true, false, 1),
        ("a read withdrawn meanwhile", true, true, true, 1),
    ] {
        let calls_made = Arc::new(AtomicUsize::new(0));
        let mut actor = actor_with(None);
        actor.yolo = true;
        actor.registry.register(Box::new(Silent {
            only_reads,
            calls: Arc::clone(&calls_made),
        }));
        if gated {
            let mut host = (*actor.host).clone();
            host.gate = Some(Arc::new(Again {
                withdraws,
                calls: Arc::clone(&calls_made),
            }));
            actor.host = Arc::new(host);
        }
        let _server = script(
            &mut actor,
            vec![calls(&[("p1", "peek", json!({}))]), done("ok")],
        )
        .await;
        let outcome = run(&mut actor).await;
        assert!(
            matches!(outcome, RunOutcome::Done(_)),
            "{case}: {outcome:?}"
        );
        assert_eq!(calls_made.load(Ordering::SeqCst), expected, "{case}");
    }
}

/// An actor of a gated host that keeps its questions, waiting on the write of `path`, then
/// forgetting the request and finding it again from what its event said.
async fn restored_write(actor: &mut AgentActor, path: &str) -> ulid::Ulid {
    let mut host = (*actor.host).clone();
    host.keeps_questions = true;
    host.gate = Some(Arc::new(OpenGate));
    actor.host = Arc::new(host);
    let write = ("w1", "write", json!({"path": path, "content": "new"}));
    let _server = script(actor, vec![calls(&[write]), done("ok")]).await;
    let RunOutcome::PermissionRequired(request) = run(actor).await else {
        panic!("the write is asked");
    };
    let asked = crate::bus::runtime::permission_asked(actor, &request, ulid::Ulid::generate());
    actor.pending = None;
    let kept = serde_json::from_value(asked["resume"].clone()).unwrap();
    assert!(!actor.restore_question(Some(kept)).await);
    assert_eq!(actor.settle_unanswered_calls(None), 0);
    // The model answers once the held call is settled.
    std::mem::forget(_server);
    request.id
}

// Given a write held for the Captain by a host that keeps its questions
// When the request is found again from its event and answered "Always"
// Then the held write runs and the rules shown are saved
#[tokio::test]
async fn a_restored_request_runs_its_call_and_saves_its_rules() {
    let mut actor = actor_with(Some(Arc::new(FakeFlows::new("ask"))));
    let file = actor.tool_context.workspace.join("a.txt");
    let request = restored_write(&mut actor, "a.txt").await;
    let outcome = resolve_permission(
        &mut actor,
        request,
        PermissionDecision::AllowAlways,
        &mut |_| {},
    )
    .await
    .unwrap();
    assert!(matches!(outcome, RunOutcome::Done(_)), "{outcome:?}");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "new");
    let store = actor.permission_store.as_ref().unwrap();
    assert!(!store.list(&RuleFilter::default()).unwrap().is_empty());
    assert_eq!(decisions(&actor)[0].outcome, Outcome::Allowed);
}

// Given such a request, answered once after what it was about has changed
// When the written rules now deny the call, or the file it writes was changed by hand
// Then the file is left as it is: the model reads the rule, or the Captain is asked again
#[tokio::test]
async fn a_late_answer_reads_the_rules_and_the_file_again() {
    for edited in [false, true] {
        let mut actor = actor_with(Some(Arc::new(FakeFlows::new("ask"))));
        let file = actor.tool_context.workspace.join("a.txt");
        std::fs::write(&file, "old").unwrap();
        let request = restored_write(&mut actor, "a.txt").await;
        if edited {
            std::fs::write(&file, "by hand").unwrap();
            let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
            let written = std::fs::File::options().write(true).open(&file).unwrap();
            written.set_modified(later).unwrap();
        } else {
            add_rule(&actor, "write", "*", Effect::Deny);
        }
        let outcome = resolve_permission(
            &mut actor,
            request,
            PermissionDecision::AllowOnce,
            &mut |_| {},
        )
        .await
        .unwrap();
        match outcome {
            RunOutcome::PermissionRequired(again) if edited => assert_ne!(again.id, request),
            RunOutcome::Done(_) if !edited => {
                let read = tool_result_of(&actor, "w1").unwrap();
                assert!(read.contains("denied by the permission rule"), "{read}");
            }
            other => panic!("edited={edited}: {other:?}"),
        }
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            if edited { "by hand" } else { "old" }
        );
    }
}
