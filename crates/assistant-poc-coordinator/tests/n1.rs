//! N1's sandbox against the real user manager and bubblewrap of this machine: nothing here is
//! simulated. These tests fail (they do not skip) where `systemd-run --user` or `bwrap` cannot
//! run, since N1 then refuses every transform.

use std::time::{Duration, Instant};

use assistant_poc_coordinator::n1::{self, N1Error, Sandbox};
use serde_json::json;

async fn sandbox() -> Sandbox {
    Sandbox::detect()
        .await
        .unwrap_or_else(|error| panic!("this machine cannot run N1: {error}"))
}

fn unit() -> String {
    n1::unit_name("assistant-n1-test")
}

fn active(unit: &str) -> bool {
    std::process::Command::new("systemctl")
        .args(["--user", "is-active", "--quiet", &format!("{unit}.scope")])
        .status()
        .is_ok_and(|s| s.success())
}

#[tokio::test]
async fn a_transform_shapes_json_input() {
    let sandbox = sandbox().await;
    let result = sandbox
        .run(
            &unit(),
            "result = {'total': sum(i['amount'] for i in data), 'n': len(data)}",
            &json!([{"amount": 2.5}, {"amount": 4}]),
        )
        .await
        .unwrap();
    assert_eq!(result, json!({"result": {"total": 6.5, "n": 2}}));
}

#[tokio::test]
async fn the_code_reaches_no_network_and_no_file_of_the_machine() {
    let sandbox = sandbox().await;
    let host = tempfile::tempdir().unwrap();
    let secret = host.path().join("secret.txt");
    std::fs::write(&secret, "SECRET-N1-MARK").unwrap();
    let home = std::env::var("HOME").unwrap();
    let code = format!(
        r#"
import os, socket
seen = {{}}
try:
    socket.create_connection(("1.1.1.1", 53), timeout=2)
    seen["net"] = "open"
except OSError:
    seen["net"] = "blocked"
try:
    socket.getaddrinfo("example.com", 80)
    seen["dns"] = "open"
except OSError:
    seen["dns"] = "blocked"
for name, path in [("host_file", {secret:?}), ("home", {home:?}), ("passwd", "/etc/passwd")]:
    try:
        os.listdir(path) if os.path.isdir(path) else open(path).read()
        seen[name] = "open"
    except OSError:
        seen[name] = "blocked"
open("scratch.txt", "w").write("ok")
seen["work"] = os.getcwd()
seen["root"] = sorted(os.listdir("/"))
result = seen
"#,
        secret = secret.display().to_string(),
    );
    let result = sandbox.run(&unit(), &code, &json!(null)).await.unwrap();
    let seen = &result["result"];
    for name in ["net", "dns", "host_file", "home", "passwd"] {
        assert_eq!(seen[name], "blocked", "{name}: {result}");
    }
    assert_eq!(seen["work"], "/work");
    let root: Vec<&str> = seen["root"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(
        !root.contains(&"home") && !root.contains(&"etc"),
        "{root:?}"
    );
    // The working directory was memory only: nothing was written on the machine.
    assert_eq!(std::fs::read_dir(host.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn an_endless_run_stops_at_the_timeout_and_leaves_no_process() {
    let sandbox = sandbox().await;
    let unit = unit();
    let started = Instant::now();
    let outcome = sandbox.run(&unit, "while True: pass", &json!(null)).await;
    assert_eq!(outcome, Err(N1Error::Timeout));
    let took = started.elapsed();
    assert!(
        took >= n1::TIMEOUT && took < n1::TIMEOUT + Duration::from_secs(4),
        "{took:?}"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!active(&unit), "{unit} still runs");
}

#[tokio::test]
// KDE notifies the desktop on every user-scope OOM kill; run this deliberately, not in the default suite.
#[ignore = "causes a desktop OOM notification; requires ASSISTANT_POC_N1_OOM_TEST=1"]
async fn a_run_over_its_memory_cap_is_killed() {
    if std::env::var("ASSISTANT_POC_N1_OOM_TEST").as_deref() != Ok("1") {
        eprintln!("memory-cap test skipped: set ASSISTANT_POC_N1_OOM_TEST=1 to run it");
        return;
    }
    let sandbox = sandbox().await;
    let unit = unit();
    let outcome = sandbox
        .run(
            &unit,
            "x = b'x' * (1024 ** 3)\nresult = len(x)",
            &json!(null),
        )
        .await;
    assert_eq!(outcome, Err(N1Error::Killed));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!active(&unit), "{unit} still runs");
}

#[tokio::test]
async fn a_process_the_code_starts_does_not_outlive_the_run() {
    let sandbox = sandbox().await;
    let unit = unit();
    let started = Instant::now();
    let result = sandbox
        .run(
            &unit,
            "import os, time\nif os.fork() == 0:\n    time.sleep(1000)\nresult = 'parent'",
            &json!(null),
        )
        .await
        .unwrap();
    assert_eq!(result, json!({"result": "parent"}));
    assert!(started.elapsed() < Duration::from_secs(5));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!active(&unit), "{unit} still runs");
}

#[tokio::test]
async fn a_cancelled_run_is_killed() {
    let sandbox = sandbox().await;
    let unit = unit();
    let running = {
        let (sandbox, unit) = (sandbox.clone(), unit.clone());
        tokio::spawn(async move { sandbox.run(&unit, "while True: pass", &json!(null)).await })
    };
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(active(&unit), "{unit} never started");
    running.abort();
    let _ = running.await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!active(&unit), "{unit} still runs after the cancellation");
}

#[tokio::test]
async fn failures_and_oversized_data_are_reported_not_run() {
    let sandbox = sandbox().await;
    let failed = sandbox
        .run(&unit(), "raise ValueError('boom-N1')", &json!(null))
        .await;
    assert!(
        matches!(&failed, Err(N1Error::Failed(stderr)) if stderr.contains("boom-N1")),
        "{failed:?}"
    );
    let no_result = sandbox.run(&unit(), "x = 1", &json!(null)).await;
    assert!(
        matches!(no_result, Err(N1Error::Failed(_))),
        "{no_result:?}"
    );
    let too_much = sandbox
        .run(&unit(), "result = 'x' * (2 * 1024 * 1024)", &json!(null))
        .await;
    assert_eq!(too_much, Err(N1Error::OutputTooLarge));
    let big_code = "#".repeat(n1::MAX_CODE + 1);
    assert!(matches!(
        sandbox.run(&unit(), &big_code, &json!(null)).await,
        Err(N1Error::Refused(_))
    ));
    let big_input = json!("x".repeat(n1::MAX_INPUT + 1));
    assert!(matches!(
        sandbox.run(&unit(), "result = 1", &big_input).await,
        Err(N1Error::Refused(_))
    ));
}
