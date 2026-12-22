//! A home whose disk is full: the page and the journal say so, and a start waits for room.

#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use assistant::AssistantDirs;
use assistant::web::{HostConfig, HostState, router};
use assistant_engine::Engine;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

async fn tasks(state: HostState) -> (StatusCode, Value) {
    let request = Request::builder()
        .uri("/api/v1/tasks")
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .body(Body::empty())
        .unwrap();
    let response = router(state).oneshot(request).await.unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&body).unwrap())
}

// Given a store that fails
// When a request needs it, with room on the disk and then with less than the floor
// Then the first is an internal error as before, the second is `507 disk_full`, and a request
//   that succeeds is left alone whatever the disk holds
#[tokio::test]
async fn a_failure_on_a_full_disk_is_named() {
    let root = tempfile::tempdir().unwrap();
    let dirs = AssistantDirs::under(root.path()).unwrap();
    dirs.create().unwrap();
    let engine = Engine::open(dirs.engine_db()).unwrap();
    let config = HostConfig {
        listen: "127.0.0.1:8711".parse().unwrap(),
        public_origin: None,
    };
    let state = HostState::new(engine, dirs.browser_db(), TOKEN.into(), &config).unwrap();
    let full = state.clone().with_full_disk_below(u64::MAX);
    assert_eq!(tasks(full.clone()).await.0, StatusCode::OK);

    rusqlite::Connection::open(dirs.engine_db())
        .unwrap()
        .execute_batch("ALTER TABLE task RENAME TO gone;")
        .unwrap();
    let (status, body) = tasks(state).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["code"], "internal");
    let (status, body) = tasks(full).await;
    assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE);
    assert_eq!(body["code"], "disk_full");
    assert_eq!(body["errors"][0]["message"], "the disk of Bosco is full");
}

/// Fills a small disk of its own, starts `serve` on it, frees it once `serve` said what is wrong,
/// and prints what `serve` prints.
const SCRIPT: &str = r#"
set -e
mount -t tmpfs -o size=60m tmpfs "$DISK"
mkdir "$DISK/home"
cat /dev/zero > "$DISK/fill" 2>/dev/null || true
"$BOSCO" --home "$DISK/home" serve --listen 127.0.0.1:0 2>&1 &
serve=$!
trap 'kill $serve' EXIT
sleep 12
rm "$DISK/fill"
wait $serve
"#;

// Given a real disk with no room left
// When `serve` starts on it, and room is made some seconds later
// Then it says once what is wrong, stays there without repeating it, and starts by itself
#[test]
fn a_start_on_a_full_disk_says_so_once_and_waits() {
    let private = ["--user", "--map-root-user", "--mount"];
    let allowed = Command::new("unshare").args(private).arg("true").output();
    if !allowed.is_ok_and(|output| output.status.success()) {
        eprintln!("not checked: this machine does not allow a private mount");
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let disk = root.path().join("disk");
    std::fs::create_dir(&disk).unwrap();
    let mut child = Command::new("unshare")
        .args(private)
        .args(["--kill-child", "--fork", "--pid", "sh", "-c", SCRIPT])
        .env("DISK", &disk)
        .env("BOSCO", env!("CARGO_BIN_EXE_bosco"))
        .env("BOSCO_TOKEN", TOKEN)
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("xdg"))
        .env_remove("BOSCO_HOME")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let started = Instant::now();
    let lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut said = Vec::new();
    for line in lines.map_while(Result::ok) {
        let last = line.starts_with("Bosco listening on");
        said.push(line);
        if last || started.elapsed() > Duration::from_secs(60) {
            break;
        }
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let count = |text: &str| said.iter().filter(|line| line.contains(text)).count();
    assert_eq!(count("error: "), 1, "{said:?}");
    assert_eq!(
        count("/disk/home/data is full: free some space on it; Bosco starts by itself once"),
        1,
        "{said:?}"
    );
    assert_eq!(
        count("there is room on the disk again: starting"),
        1,
        "{said:?}"
    );
    assert_eq!(count("Bosco listening on"), 1, "{said:?}");
}
