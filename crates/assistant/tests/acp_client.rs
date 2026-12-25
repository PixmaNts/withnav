//! Bosco's ACP client against a scripted agent (`fixtures/acp_agent.py`).
#![cfg(unix)]
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use assistant::acp::{
    Agent, End, Mode, Outcome, PermissionRequest, STARTUP, ToolUse, Work, probe, run,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

fn agent(dir: &Path, scenario: &str) -> Agent {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/acp_agent.py");
    Agent {
        argv: ["python3", script, scenario].map(String::from).to_vec(),
        cwd: dir.to_path_buf(),
        env: BTreeMap::from([("TOKEN".into(), "sentinel-token".into())]),
        startup: STARTUP,
        redact: Vec::new(),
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
    assert!(matches!(outcome.end, End::NotStarted { why } if why.contains("démarrer")));

    let cancelled = work(Mode::Own);
    cancelled.cancel.cancel();
    let outcome = run(&agent(dir.path(), "normal"), cancelled, refuse).await;
    assert!(matches!(outcome.end, End::NotStarted { .. }));
}

#[tokio::test]
async fn an_endless_line_ends_the_link() {
    let (outcome, _) = simple("long-line", Mode::Own).await;
    assert!(matches!(outcome.end, End::Unknown { why } if why.contains("plus de")));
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

/// Every permission request of a scenario, each refused.
async fn asked(scenario: &str) -> Vec<PermissionRequest> {
    let dir = tempfile::tempdir().unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    let outcome = run(
        &agent(dir.path(), scenario),
        work(Mode::Own),
        move |request| {
            seen.lock().unwrap().push(request);
            async { None }
        },
    )
    .await;
    assert_eq!(outcome.end, End::Finished);
    asked.lock().unwrap().clone()
}

#[tokio::test]
async fn a_partial_permission_request_is_shown_with_the_whole_call() {
    let asked = asked("partial-call").await;
    assert_eq!(
        asked[0].call,
        json!({
            "toolCallId": "c1",
            "status": "pending",
            "title": "run [redacted]",
            "kind": "execute",
            "rawInput": {"command": "echo [redacted]"},
            "locations": [{"path": "/a"}],
            "content": [{"type": "content", "content": "[redacted]"}],
        })
    );
    assert!(!asked[0].incomplete);
    // Completed: forgotten, so only the id is left.
    assert_eq!(asked[1].call, json!({"toolCallId": "c1"}));
    assert!(asked[1].incomplete);
    // Too big to keep: the field is left out and the handler told.
    assert_eq!(asked[2].call, json!({"toolCallId": "c3", "title": "big"}));
    assert!(asked[2].incomplete);
}

#[tokio::test]
async fn the_mode_reported_is_the_one_the_agent_settled_on() {
    for scenario in ["settles-mode", "settles-update", "settles-reply"] {
        let (outcome, _) = simple(scenario, Mode::Bypass).await;
        assert_eq!(outcome.mode.as_deref(), Some("plan"), "{scenario}");
        let note = outcome.mode_note.expect(scenario);
        assert!(note.contains("bypass") && note.contains("plan"), "{note}");
    }
}

#[tokio::test]
async fn the_reply_to_a_cancel_says_how_the_turn_really_ended() {
    for (scenario, end) in [
        ("stop-cancelled", End::Cancelled { confirmed: true }),
        ("stop-error", End::Cancelled { confirmed: false }),
        ("stop-end_turn", End::Finished),
        ("stop-refusal", End::Refused),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut short = work(Mode::Own);
        let cancel = short.cancel.clone();
        short.deadline = Duration::from_secs(30);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            cancel.cancel();
        });
        let outcome = run(&agent(dir.path(), scenario), short, refuse).await;
        assert_eq!(outcome.end, end, "{scenario}");
    }
}

#[tokio::test]
async fn a_secret_cut_short_is_still_redacted() {
    let (outcome, _) = simple("secret-cut", Mode::Own).await;
    assert!(outcome.truncated);
    assert!(
        !outcome.answer.contains("sentin"),
        "answer kept the beginning"
    );
    assert!(!outcome.answer.ends_with('z'), "nothing follows a cut");

    let (outcome, _) = simple("secret-error", Mode::Own).await;
    let End::Unknown { why } = outcome.end else {
        panic!("{:?}", outcome.end);
    };
    assert!(!why.contains("sentin"), "{why}");
}

#[tokio::test]
async fn a_withdrawn_permission_is_not_granted_and_the_work_time_runs_again() {
    let dir = tempfile::tempdir().unwrap();
    let outcome = run(&agent(dir.path(), "withdraw"), work(Mode::Own), |_| {
        std::future::pending::<Option<String>>()
    })
    .await;
    assert_eq!(outcome.end, End::Finished);
    assert_eq!(outcome.answer, "cancelled");

    let mut short = work(Mode::Own);
    short.deadline = Duration::from_millis(300);
    let hanging = agent(dir.path(), "withdraw-hang");
    let run = run(&hanging, short, |_| {
        std::future::pending::<Option<String>>()
    });
    let outcome = tokio::time::timeout(Duration::from_secs(20), run).await;
    assert_eq!(outcome.unwrap().end, End::TimedOut { confirmed: false });
}

#[tokio::test]
async fn nothing_is_approved_once_cancelled() {
    for _ in 0..10 {
        let dir = tempfile::tempdir().unwrap();
        let work = work(Mode::Own);
        let cancel = work.cancel.clone();
        let outcome = run(&agent(dir.path(), "cancel-answered"), work, move |_| {
            cancel.cancel();
            std::future::ready(Some("a".to_string()))
        })
        .await;
        assert_eq!(outcome.answer, "cancelled,session/cancel");
    }
}

#[tokio::test]
async fn a_flood_cannot_hide_the_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let mut short = work(Mode::Own);
    short.deadline = Duration::from_millis(300);
    let agent = agent(dir.path(), "flood-forever");
    let outcome = tokio::time::timeout(Duration::from_secs(20), run(&agent, short, refuse)).await;
    assert_eq!(outcome.unwrap().end, End::TimedOut { confirmed: false });
}

#[tokio::test]
async fn a_handler_that_panics_before_its_future_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let outcome = run(
        &agent(dir.path(), "permission"),
        work(Mode::Own),
        |request| {
            assert!(request.options.is_empty(), "handler gone");
            std::future::ready(None)
        },
    )
    .await;
    assert_eq!(outcome.answer, "r");
}

#[tokio::test]
async fn separate_messages_are_separated() {
    let (outcome, _) = simple("messages", Mode::Own).await;
    assert_eq!(outcome.answer, "one more\n\ntwo!");
}

#[tokio::test]
async fn the_callers_extra_secrets_are_redacted_too() {
    let dir = tempfile::tempdir().unwrap();
    let mut bearer = agent(dir.path(), "secret-inner");
    bearer.env = BTreeMap::from([("TOKEN".into(), "Bearer inner-secret".into())]);
    bearer.redact = vec!["inner-secret".into()];
    let outcome = run(&bearer, work(Mode::Own), refuse).await;
    assert_eq!(outcome.answer, "[redacted]");
}

#[tokio::test]
async fn two_permissions_are_answered_as_the_handler_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let count = Arc::new(Mutex::new(0));
    let outcome = run(&agent(dir.path(), "two-asks"), work(Mode::Own), move |_| {
        let mut count = count.lock().unwrap();
        *count += 1;
        let first = *count == 1;
        async move {
            if first {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Some(if first { "a" } else { "r" }.to_string())
        }
    })
    .await;
    assert_eq!(outcome.answer, "second=r first=a ");
}

#[tokio::test]
async fn the_agents_own_limits_and_unknown_reasons() {
    for scenario in ["max_tokens", "max_turn_requests"] {
        let (outcome, _) = simple(scenario, Mode::Own).await;
        assert_eq!(outcome.end, End::Finished);
        assert!(outcome.truncated);
    }
    let (outcome, _) = simple("whatever", Mode::Own).await;
    assert!(matches!(outcome.end, End::Unknown { .. }));
}

#[tokio::test]
async fn a_large_prompt_crosses_a_flood() {
    let dir = tempfile::tempdir().unwrap();
    let mut large = work(Mode::Own);
    large.prompt = "p".repeat(2 * 1024 * 1024);
    let agent = agent(dir.path(), "flood");
    let outcome = tokio::time::timeout(Duration::from_secs(60), run(&agent, large, refuse)).await;
    let outcome = outcome.unwrap();
    assert_eq!(outcome.end, End::Finished);
    assert_eq!(outcome.answer, "Hello world");
}

#[tokio::test]
async fn dropping_the_run_kills_the_agent_and_its_children() {
    let dir = tempfile::tempdir().unwrap();
    let agent = agent(dir.path(), "cancel-ignored");
    let pid = dir.path().join("grandchild.pid");
    let running = tokio::spawn(async move { run(&agent, work(Mode::Own), refuse).await });
    while std::fs::read_to_string(&pid).map_or(true, |p| p.is_empty()) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    running.abort();
    assert!(gone(&pid).await);
}

#[tokio::test]
async fn an_update_about_the_model_says_nothing_of_the_mode() {
    let (outcome, _) = simple("settles-model", Mode::Bypass).await;
    assert_eq!(outcome.mode.as_deref(), Some("bypassPermissions"));
    assert_eq!(outcome.mode_note, None);
}

#[tokio::test]
async fn a_cut_list_of_tools_leaves_the_answer_as_it_is() {
    let (outcome, _) = simple("many-tools", Mode::Own).await;
    assert!(outcome.truncated);
    // "s" begins the declared secret.
    assert_eq!(outcome.answer, "yes");
}

#[tokio::test]
async fn an_endless_flood_does_not_delay_the_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let mut short = work(Mode::Own);
    short.deadline = Duration::from_millis(100);
    let agent = agent(dir.path(), "flood-ahead");
    // The deadline, then the grace of a cancel that is never answered.
    let outcome = tokio::time::timeout(Duration::from_secs(8), run(&agent, short, refuse)).await;
    let outcome = outcome.expect("the deadline was missed");
    assert_eq!(outcome.end, End::TimedOut { confirmed: false });
}

#[tokio::test]
async fn no_time_left_fires_before_anything_waiting_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut spent = work(Mode::Own);
    spent.deadline = Duration::ZERO;
    run(&agent(dir.path(), "answered-ahead"), spent, refuse).await;
    assert!(sent(&received(dir.path()), "session/cancel").is_some());
}
