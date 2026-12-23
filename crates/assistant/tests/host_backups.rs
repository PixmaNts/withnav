//! Backups from the owner's page: written beside the home's data, listed, deleted, one at a time.

#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use assistant::AssistantDirs;
use assistant::pairing::PairingStore;
use assistant::web::{HostConfig, HostState, router};
use assistant_engine::Engine;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const ORIGIN: &str = "http://127.0.0.1:8711";
const PATH: &str = "/api/v1/admin/backups";

struct Home {
    root: tempfile::TempDir,
    app: axum::Router,
    cookie: String,
    _engine: Engine,
}

impl Home {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(root.path()).unwrap();
        dirs.create().unwrap();
        std::fs::write(dirs.config_dir.join("config.json"), "{}").unwrap();
        let engine = Engine::open(dirs.engine_db()).unwrap();
        let config = HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: None,
        };
        let state = HostState::new(engine.clone(), dirs.browser_db(), TOKEN.into(), &config)
            .unwrap()
            .with_assistant_dirs(&dirs);
        let app = router(state);
        let code = PairingStore::open(&dirs.browser_db())
            .unwrap()
            .mint_code(time::OffsetDateTime::now_utc().unix_timestamp() * 1000)
            .unwrap();
        let paired = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/pair/exchange")
                    .header(header::ORIGIN, ORIGIN)
                    .body(Body::from(json!({"code": code}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let cookie = paired.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split_once("; ")
            .unwrap()
            .0
            .to_owned();
        Self {
            root,
            app,
            cookie,
            _engine: engine,
        }
    }

    fn backups(&self) -> PathBuf {
        self.root.path().join("backups")
    }

    async fn send(&self, method: &str, path: &str, headers: &[(&str, &str)]) -> Response {
        let mut request = Request::builder().method(method).uri(path);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        self.app
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    async fn owner(&self, method: &str, path: &str) -> Response {
        self.send(
            method,
            path,
            &[
                ("cookie", &self.cookie),
                ("origin", ORIGIN),
                ("x-assistant-request", "1"),
            ],
        )
        .await
    }
}

async fn body(response: Response) -> Value {
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

#[cfg(unix)]
fn assert_private(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let metadata = std::fs::metadata(path).unwrap();
    let wanted = if metadata.is_dir() { 0o700 } else { 0o600 };
    assert_eq!(
        metadata.permissions().mode() & 0o777,
        wanted,
        "{}",
        path.display()
    );
    if metadata.is_dir() {
        for entry in std::fs::read_dir(path).unwrap() {
            assert_private(&entry.unwrap().path());
        }
    }
}

// Given a home
// When the owner writes a backup from the page, lists and deletes it
// Then it is a private, restorable backup beside the data, listed with its date and size and
//   its restore command, and gone once deleted
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_writes_lists_and_deletes_a_private_backup() {
    let home = Home::new().await;
    let listed = body(home.owner("GET", PATH).await).await;
    assert_eq!(listed["backups"], json!([]));
    assert_eq!(listed["directory"], home.backups().to_str().unwrap());
    let response = home.owner("POST", PATH).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let made = body(response).await;
    let name = made["name"].as_str().unwrap().to_owned();
    let folder = home.backups().join(&name);
    #[cfg(unix)]
    assert_private(&home.backups());
    assert!(made["size_bytes"].as_u64().unwrap() > 0);
    assert!(made["created_at"].as_str().unwrap().contains('T'));
    assert_eq!(made["complete"], true);
    assert_eq!(
        made["restore_command"],
        format!(
            "bosco --home NOUVEAU_DOSSIER restore '{}'",
            folder.display()
        )
    );
    let elsewhere = tempfile::tempdir().unwrap();
    assistant::restore::restore(&folder, &elsewhere.path().join("home")).unwrap();
    let listed = body(home.owner("GET", PATH).await).await;
    assert_eq!(listed["backups"], json!([made]));
    let response = home.owner("DELETE", &format!("{PATH}/{name}")).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(!folder.exists());
}

// Given names that are not a backup of the page, and callers that are not the owner's page
// When they ask to delete or create
// Then nothing outside the page's backups is removed and nothing is written
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_backup_of_the_page_can_be_deleted_and_only_by_the_owner() {
    let home = Home::new().await;
    std::fs::create_dir_all(home.backups().join("mine")).unwrap();
    for name in ["mine", "%2E%2E", "backup-..%2Fconfig", "backup-absent"] {
        let response = home.owner("DELETE", &format!("{PATH}/{name}")).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{name}");
    }
    assert!(home.backups().join("mine").exists());
    assert!(home.root.path().join("config").exists());
    let bearer = format!("Bearer {TOKEN}");
    let response = home.send("POST", PATH, &[("authorization", &bearer)]).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = home
        .send(
            "POST",
            PATH,
            &[("cookie", &home.cookie), ("origin", ORIGIN)],
        )
        .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(std::fs::read_dir(home.backups()).unwrap().count(), 1);
}

// Given a backup that is still being written
// When the owner asks for another, or deletes one
// Then both are refused as busy, and the first one completes
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_backup_runs_at_a_time() {
    let home = std::sync::Arc::new(Home::new().await);
    let slow = rusqlite::Connection::open(home.root.path().join("data/slow.db")).unwrap();
    slow.execute_batch("CREATE TABLE t(x); BEGIN EXCLUSIVE; INSERT INTO t VALUES (1);")
        .unwrap();
    let first = tokio::spawn({
        let home = home.clone();
        async move { home.owner("POST", PATH).await.status() }
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    let response = home.owner("POST", PATH).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(body(response).await["code"], "backup_running");
    let response = home.owner("DELETE", &format!("{PATH}/backup-x")).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    slow.execute_batch("COMMIT;").unwrap();
    assert_eq!(first.await.unwrap(), StatusCode::CREATED);
}

// Given a link inside a copied folder
// When the owner lists backups and writes one
// Then the link is named as left out, before and in the answer
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_page_names_what_a_backup_leaves_out() {
    let home = Home::new().await;
    let link = home.root.path().join("config/linked");
    std::os::unix::fs::symlink("/nowhere", &link).unwrap();
    let left_out = json!([{"kind": "link", "path": link}]);
    let listed = body(home.owner("GET", PATH).await).await;
    assert_eq!(listed["not_included"], left_out);
    let made = body(home.owner("POST", PATH).await).await;
    assert_eq!(made["not_included"], left_out);
}

// Given a `backups` folder that is a link
// When the owner lists, writes or deletes
// Then the three refuse, and nothing behind the link is read or removed
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_linked_backup_folder_is_refused_by_list_create_and_delete() {
    let home = Home::new().await;
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::create_dir(elsewhere.path().join("backup-kept")).unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), home.backups()).unwrap();
    for (method, path) in [
        ("GET", PATH.to_owned()),
        ("POST", PATH.to_owned()),
        ("DELETE", format!("{PATH}/backup-kept")),
    ] {
        let response = home.owner(method, &path).await;
        assert_eq!(response.status(), StatusCode::CONFLICT, "{method}");
        assert_eq!(body(response).await["code"], "backup_location");
    }
    assert!(elsewhere.path().join("backup-kept").exists());
}

// Given a deletion that stops half way
// When the backups are listed
// Then the remains are shown as incomplete
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deletion_cut_half_way_leaves_an_incomplete_backup() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new().await;
    let made = body(home.owner("POST", PATH).await).await;
    let name = made["name"].as_str().unwrap().to_owned();
    // Made after the manifest, so a plain recursive delete reaches it first on tmpfs.
    let locked = home.backups().join(&name).join("zz-locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::write(locked.join("file"), "x").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
    let response = home.owner("DELETE", &format!("{PATH}/{name}")).await;
    let listed = body(home.owner("GET", PATH).await).await;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(listed["backups"][0]["complete"], false);
}

// Given a temporary file that is there when a folder is listed and gone before it is copied
// When the backup is written
// Then it succeeds without that file
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_that_vanishes_during_the_copy_does_not_fail_the_backup() {
    let home = std::sync::Arc::new(Home::new().await);
    // Copied first, and held locked so the later file can be removed meanwhile.
    let slow = rusqlite::Connection::open(home.root.path().join("data/a-slow.db")).unwrap();
    slow.execute_batch("CREATE TABLE t(x); BEGIN EXCLUSIVE; INSERT INTO t VALUES (1);")
        .unwrap();
    let temporary = home.root.path().join("data/z-state.tmp");
    std::fs::write(&temporary, "x").unwrap();
    let first = tokio::spawn({
        let home = home.clone();
        async move { home.owner("POST", PATH).await }
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    std::fs::remove_file(&temporary).unwrap();
    slow.execute_batch("COMMIT;").unwrap();
    let response = first.await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let made = body(response).await;
    let folder = home.backups().join(made["name"].as_str().unwrap());
    assert!(folder.join("data/a-slow.db").exists());
    assert!(!folder.join("data/z-state.tmp").exists());
}
