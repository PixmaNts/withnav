//! A home whose disk is full: the page and the journal say so, and a start ends with that reason.

#![cfg(unix)]

use std::process::Command;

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

/// Fills a small disk of its own, starts `serve` on it without a token, then with one, then once
/// more after the disk was freed. Prints what `serve` prints and how each start ended.
const SCRIPT: &str = r#"
mount -t tmpfs -o size=60m tmpfs "$DISK" || exit 9
mkdir "$DISK/home"
cat /dev/zero > "$DISK/fill" 2>/dev/null
start() { timeout 10 "$BOSCO" --home "$DISK/home" serve --listen 127.0.0.1:0 2>&1; echo "ended $?"; }
(unset BOSCO_TOKEN; start)
start
rm "$DISK/fill"
start
"#;

// Given a real disk with no room left
// When `serve` starts on it without its token, then with it, then once there is room
// Then the first says what it says on any disk, the second ends naming the disk, in one line,
//   and the last one runs
#[test]
fn a_start_on_a_full_disk_names_it_and_ends() {
    let private = ["--user", "--map-root-user", "--mount"];
    let allowed = Command::new("unshare").args(private).arg("true").output();
    if !allowed.is_ok_and(|output| output.status.success()) {
        assert!(
            std::env::var_os("GITHUB_ACTIONS").is_none(),
            "unshare --user --map-root-user --mount is required to verify a full disk"
        );
        eprintln!("ignored: this machine does not allow a private mount");
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let disk = root.path().join("disk");
    std::fs::create_dir(&disk).unwrap();
    let output = Command::new("unshare")
        .args(private)
        .args(["sh", "-c", SCRIPT])
        .env("DISK", &disk)
        .env("BOSCO", env!("CARGO_BIN_EXE_bosco"))
        .env("BOSCO_TOKEN", TOKEN)
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("xdg"))
        .env_remove("BOSCO_HOME")
        .output()
        .unwrap();
    let said = String::from_utf8(output.stdout).unwrap();
    let starts: Vec<&str> = said.split_inclusive("ended ").collect();
    assert_eq!(starts.len(), 4, "{said}");
    assert_eq!(
        starts[0],
        "error: the host-token credential or BOSCO_TOKEN must be set before serving\nended "
    );
    assert!(starts[1].starts_with("1\n"), "{said}");
    let errors: Vec<&str> = starts[1]
        .lines()
        .filter(|line| line.starts_with("error: "))
        .collect();
    let named = format!(
        "error: the disk that holds {}/home/data is full: free some space on it (",
        disk.display()
    );
    assert_eq!(errors.len(), 1, "{said}");
    assert!(errors[0].starts_with(&named), "{said}");
    assert!(starts[2].starts_with("1\n"), "{said}");
    assert!(starts[2].contains("Bosco listening on"), "{said}");
}
