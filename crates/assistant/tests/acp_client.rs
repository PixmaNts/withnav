//! Bosco's ACP client against a scripted agent (`fixtures/acp_agent.py`).
#![cfg(unix)]
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use assistant::acp::{
    Agent, End, Mode, Outcome, PermissionRequest, STARTUP, ToolUse, Work, probe, run,
};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

fn agent(dir: &Path, scenario: &str) -> Agent {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/acp_agent.py");
    Agent {
        argv: ["python3", script, scenario].map(String::from).to_vec(),
        cwd: dir.to_path_buf(),
        env: BTreeMap::from([("TOKEN".into(), "sentinel-token".into())]),
        startup: STARTUP,
    }
}

fn work(mode: Mode) -> Work {
    Work {
        prompt: "go".into(),
        mode,
        deadline: Duration::from_secs(30),
        cancel: CancellationToken::new(),
    }
}

async fn refuse(_: PermissionRequest) -> Option<String> {
    None
}

async fn simple(scenario: &str, mode: Mode) -> (Outcome, Vec<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let outcome = run(&agent(dir.path(), scenario), work(mode), refuse).await;
    (outcome, received(dir.path()))
}

fn received(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("received.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn sent<'a>(received: &'a [Value], method: &str) -> Option<&'a Value> {
    received.iter().find(|m| m["method"] == method)
}

#[tokio::test]
async fn an_answer_and_its_tools_are_collected() {
    let (outcome, received) = simple("normal", Mode::Own).await;
    assert_eq!(outcome.end, End::Finished);
    assert_eq!(outcome.answer, "Hello world");
    assert_eq!(
        outcome.tools,
        [ToolUse {
            id: "t1".into(),
            title: "read a.txt".into(),
            kind: "read".into(),
            status: "completed".into()
        }]
    );
    assert_eq!(outcome.agent_name.as_deref(), Some("fake"));
    assert_eq!(outcome.agent_version.as_deref(), Some("1.2"));
    assert_eq!(outcome.mode.as_deref(), Some("default"));
    assert_eq!(outcome.mode_note, None);
    assert!(!outcome.truncated);
    let hello = &sent(&received, "initialize").unwrap()["params"];
    assert_eq!(hello["protocolVersion"], 1);
    assert_eq!(hello["clientCapabilities"]["terminal"], false);
    assert_eq!(hello["clientCapabilities"]["fs"]["readTextFile"], false);
    assert_eq!(hello["clientCapabilities"]["fs"]["writeTextFile"], false);
    assert!(sent(&received, "session/set_mode").is_none());
}

#[tokio::test]
async fn messages_before_the_session_opens_are_taken_and_grant_nothing() {
    let (outcome, received) = simple("early", Mode::Own).await;
    assert_eq!(outcome.end, End::Finished);
    assert_eq!(outcome.answer, "Hello world");
    let answer = |id: &str| received.iter().find(|m| m["id"] == id).unwrap();
    assert_eq!(answer("e1")["error"]["code"], -32601);
    assert_eq!(answer("e2")["result"]["outcome"]["outcome"], "cancelled");
}

#[tokio::test]
async fn bypass_is_set_by_whatever_the_agent_announces() {
    for (scenario, mode) in [
        ("bypass", "bypassPermissions"),
        ("codex", "agent-full-access"),
    ] {
        let (outcome, received) = simple(scenario, Mode::Bypass).await;
        assert_eq!(
            sent(&received, "session/set_mode").unwrap()["params"]["modeId"],
            mode
        );
        assert_eq!(outcome.mode.as_deref(), Some(mode));
        assert_eq!(outcome.mode_note, None);
    }
    let (outcome, received) = simple("nav", Mode::Bypass).await;
    let set = &sent(&received, "session/set_config_option").unwrap()["params"];
    assert_eq!(set["configId"], "bypass");
    assert_eq!(set["value"], "on");
    assert_eq!(outcome.mode.as_deref(), Some("bypass"));
    assert_eq!(outcome.mode_note, None);
}

#[tokio::test]
async fn an_agent_without_bypass_or_refusing_it_keeps_its_mode_and_the_result_says_so() {
    for (scenario, mode) in [
        ("normal", Some("default")),
        ("set-fails", Some("default")),
        ("no-modes", None),
    ] {
        let (outcome, _) = simple(scenario, Mode::Bypass).await;
        assert_eq!(outcome.end, End::Finished, "{scenario}");
        assert_eq!(outcome.mode.as_deref(), mode, "{scenario}");
        assert!(outcome.mode_note.unwrap().contains("bypass"), "{scenario}");
    }
    let (outcome, received) = simple("normal", Mode::Named("plan".into())).await;
    assert_eq!(
        sent(&received, "session/set_mode").unwrap()["params"]["modeId"],
        "plan"
    );
    assert_eq!(outcome.mode.as_deref(), Some("plan"));
}

async fn answered(scenario: &str, choice: Option<&'static str>) -> Outcome {
    let dir = tempfile::tempdir().unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    let outcome = run(
        &agent(dir.path(), scenario),
        work(Mode::Own),
        move |request| {
            seen.lock().unwrap().push(request);
            async move { choice.map(String::from) }
        },
    )
    .await;
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].call["title"], "rm [redacted]");
    assert_eq!(asked[0].options[0].kind, "allow_once");
    outcome
}

#[tokio::test]
async fn a_permission_is_answered_with_an_offered_option_or_refused() {
    assert_eq!(answered("permission", Some("a")).await.answer, "a");
    assert_eq!(answered("permission", Some("r")).await.answer, "r");
    assert_eq!(answered("permission", None).await.answer, "r");
    assert_eq!(
        answered("permission-unknown-option", Some("yes"))
            .await
            .answer,
        "r"
    );
    assert_eq!(
        answered("permission-no-reject", None).await.answer,
        "cancelled"
    );
}

#[tokio::test]
async fn a_handler_that_dies_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let outcome = run(
        &agent(dir.path(), "permission"),
        work(Mode::Own),
        |_| async {
            if true {
                panic!("handler gone");
            }
            Some("a".to_string())
        },
    )
    .await;
    assert_eq!(outcome.answer, "r");
}

#[tokio::test]
async fn a_cancel_is_sent_and_answers_the_pending_permission() {
    let dir = tempfile::tempdir().unwrap();
    let work = work(Mode::Own);
    let cancel = work.cancel.clone();
    let outcome = run(&agent(dir.path(), "cancel-answered"), work, move |_| {
        cancel.cancel();
        std::future::pending::<Option<String>>()
    })
    .await;
    assert_eq!(outcome.end, End::Cancelled { confirmed: true });
    assert_eq!(outcome.answer, "cancelled,session/cancel");
}

/// Gone, or a zombie waiting to be reaped.
async fn gone(pid_file: &Path) -> bool {
    let pid = std::fs::read_to_string(pid_file).unwrap();
    for _ in 0..100 {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) if !stat.contains(") Z ") => {
                tokio::time::sleep(Duration::from_millis(20)).await
            }
            _ => return true,
        }
    }
    false
}

#[tokio::test]
async fn an_agent_ignoring_a_cancel_is_killed_with_its_children() {
    let dir = tempfile::tempdir().unwrap();
    let work = work(Mode::Own);
    let cancel = work.cancel.clone();
    let pid = dir.path().join("grandchild.pid");
    let started = pid.clone();
    tokio::spawn(async move {
        while std::fs::read_to_string(&started).map_or(true, |p| p.is_empty()) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        cancel.cancel();
    });
    let outcome = run(&agent(dir.path(), "cancel-ignored"), work, refuse).await;
    assert_eq!(outcome.end, End::Cancelled { confirmed: false });
    assert!(gone(&pid).await);
}

#[tokio::test]
async fn the_deadline_counts_work_and_not_the_wait_for_a_permission() {
    let dir = tempfile::tempdir().unwrap();
    let mut short = work(Mode::Own);
    short.deadline = Duration::from_millis(500);
    let outcome = run(
        &agent(dir.path(), "slow-after-permission"),
        short,
        |_| async {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            Some("a".to_string())
        },
    )
    .await;
    assert_eq!(outcome.end, End::Finished);

    let mut short = work(Mode::Own);
    short.deadline = Duration::from_millis(300);
    let outcome = run(&agent(dir.path(), "cancel-ignored"), short, refuse).await;
    assert_eq!(outcome.end, End::TimedOut { confirmed: false });
    assert_eq!(outcome.answer, "working");
}

#[tokio::test]
async fn a_death_before_the_prompt_is_not_started_and_after_it_unknown() {
    let (outcome, received) = simple("dies-before", Mode::Own).await;
    assert!(
        matches!(outcome.end, End::NotStarted { .. }),
        "{:?}",
        outcome.end
    );
    assert!(sent(&received, "session/prompt").is_none());

    let (outcome, _) = simple("dies-after", Mode::Own).await;
    let End::Unknown { why } = outcome.end else {
        panic!("{:?}", outcome.end);
    };
    assert!(why.contains("boom [redacted]"), "{why}");
    assert_eq!(outcome.answer, "half");

    let (outcome, _) = simple("error", Mode::Own).await;
    assert!(matches!(outcome.end, End::Unknown { why } if why.contains("model failed")));
    let (outcome, _) = simple("refusal", Mode::Own).await;
    assert_eq!(outcome.end, End::Refused);
}

#[tokio::test]
async fn what_cannot_start_is_said_and_bounded_in_time() {
    let dir = tempfile::tempdir().unwrap();
    for argv in [vec![], vec!["/nonexistent/agent".to_string()]] {
        let mut bad = agent(dir.path(), "normal");
        bad.argv = argv;
        let outcome = run(&bad, work(Mode::Own), refuse).await;
        assert!(matches!(outcome.end, End::NotStarted { .. }));
    }
    let mut relative = agent(dir.path(), "normal");
    relative.cwd = "relative".into();
    let outcome = run(&relative, work(Mode::Own), refuse).await;
    assert!(matches!(outcome.end, End::NotStarted { .. }));

    let mut hung = agent(dir.path(), "hang-start");
    hung.startup = Duration::from_millis(300);
    let outcome = run(&hung, work(Mode::Own), refuse).await;
    assert!(matches!(outcome.end, End::NotStarted { why } if why.contains("start")));

    let cancelled = work(Mode::Own);
    cancelled.cancel.cancel();
    let outcome = run(&agent(dir.path(), "normal"), cancelled, refuse).await;
    assert!(matches!(outcome.end, End::NotStarted { .. }));
}

#[tokio::test]
async fn an_endless_line_ends_the_link() {
    let (outcome, _) = simple("long-line", Mode::Own).await;
    assert!(matches!(outcome.end, End::Unknown { why } if why.contains("longer")));
}

#[tokio::test]
async fn only_this_sessions_answer_counts_and_unknown_requests_are_refused() {
    let (outcome, _) = simple("noise", Mode::Own).await;
    assert_eq!(outcome.end, End::Finished);
    assert_eq!(outcome.answer, "-32601 cancelled");
    assert!(outcome.tools.is_empty());
}

#[tokio::test]
async fn the_answer_and_the_tools_are_bounded() {
    let (outcome, _) = simple("much", Mode::Own).await;
    assert_eq!(outcome.end, End::Finished);
    assert!(outcome.truncated);
    assert_eq!(outcome.answer.len(), 256 * 1024);
    assert_eq!(outcome.tools.len(), 100);
    assert!(outcome.tools[0].title.chars().count() <= 200);
}

#[tokio::test]
async fn the_agent_gets_the_declared_variables_and_none_of_the_hosts_others() {
    let (outcome, _) = simple("env", Mode::Own).await;
    let (names, token) = outcome.answer.rsplit_once(' ').unwrap();
    assert_eq!(token, "[redacted]");
    let names: Vec<String> = serde_json::from_str(names).unwrap();
    assert!(names.contains(&"TOKEN".to_string()));
    // Cargo gives this test process variables of its own, which must stay here.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    assert!(!names.iter().any(|n| n.starts_with("CARGO")), "{names:?}");
}

#[tokio::test]
async fn a_probe_tells_what_the_agent_announces_and_sends_no_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let found = probe(&agent(dir.path(), "nav"), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(found.agent_name.as_deref(), Some("fake"));
    assert_eq!(found.agent_version.as_deref(), Some("1.2"));
    assert_eq!(found.modes, ["bypass", "build", "plan"]);
    assert!(found.bypass && !found.sign_in_needed);
    assert!(sent(&received(dir.path()), "session/prompt").is_none());

    let found = probe(&agent(dir.path(), "sign-in"), CancellationToken::new())
        .await
        .unwrap();
    assert!(found.sign_in_needed && !found.bypass);
    let error = probe(&agent(dir.path(), "dies-before"), CancellationToken::new())
        .await
        .unwrap_err();
    assert!(!error.is_empty());
}
