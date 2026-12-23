//! An extension through the real program: written in the owner's editor, proposed to a running
//! Bosco, approved, used, backed up, and found again after a restart.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use withnav_harness::permission::rules::RuleFilter;
use withnav_harness::permission::store::PermissionStore;

const BIN: &str = env!("CARGO_BIN_EXE_bosco");

const TOML: &str = r#"
id = "notes"
title = "Notes"
api = 1
[views.page]
place = "bar"
[tools.add]
label = "Ajouter"
description = "Une note de plus."
input = { text = "string" }
labels = { text = "Note" }
[tools.load]
label = "Importer"
description = "Lit un fichier, une note par ligne."
input = { file = "file" }
labels = { file = "Fichier" }
"#;
const PROGRAM: &str = r#"
def page():
    rows = sql("SELECT text FROM note ORDER BY id")
    return {"title": "Notes", "summary": f"{len(rows)} notes.", "do": [{"tool": "add"}],
            "blocks": [{"type": "list", "items": [{"title": r["text"]} for r in rows]}]}

def add(text):
    sql("INSERT INTO note(text) VALUES (?)", text)
    return "Noté."

def load(file):
    return str(sql("INSERT INTO note(text) VALUES (?)", [[line] for line in file["text"].splitlines()]))
"#;
const SCHEMA: &str = "-- step 1\nCREATE TABLE note(id INTEGER PRIMARY KEY, text TEXT NOT NULL);\n";
const TEST: &str = r#"{"title": "Deux notes", "steps": [
  {"call": "add", "args": {"text": "Lait"}, "expect": {"says": "Noté"}},
  {"call": "page", "expect": {"shows": ["1 notes", "Lait"], "buttons": ["add"]}}]}"#;

struct Home {
    root: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        // Beside the program: an extension needs the worker that sits next to it.
        assert!(
            Path::new(BIN).with_file_name("bosco-n1-worker").is_file(),
            "build assistant-n1-worker first"
        );
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("home/config");
        std::fs::create_dir_all(&config).unwrap();
        let off = json!({"authentication": "off-anyone-can-take-control"});
        std::fs::write(config.join("bosco.json"), off.to_string()).unwrap();
        let home = Self { root };
        for (name, text) in [
            ("extension.toml", TOML),
            ("main.py", PROGRAM),
            ("schema.sql", SCHEMA),
            ("tests/two.json", TEST),
        ] {
            let path = home.folder().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        home
    }

    fn path(&self) -> PathBuf {
        self.root.path().join("home")
    }

    fn data(&self) -> PathBuf {
        self.path().join("data")
    }

    /// Where the owner writes it, in his editor.
    fn folder(&self) -> PathBuf {
        self.root.path().join("notes")
    }

    fn command(&self) -> Command {
        let mut command = Command::new(BIN);
        command
            .arg("--home")
            .arg(self.path())
            .env_remove("BOSCO_HOME")
            .env_remove("BOSCO_LOG")
            .env_remove(assistant::vault::KEY_FILE_ENV)
            .env_remove(assistant::vault::CREDENTIALS_ENV)
            .env("XDG_CONFIG_HOME", self.root.path().join("xdg-config"))
            .env("BOSCO_TOKEN", "0123456789abcdef0123456789abcdef");
        command
    }

    fn ext(&self, verb: &str, more: &[&str]) -> Output {
        let mut command = self.command();
        command
            .args(["ext", verb])
            .arg(self.folder())
            .args(more)
            .output()
            .unwrap()
    }

    fn serve(&self) -> Server {
        let mut command = self.command();
        command
            .args(["serve", "--listen", "127.0.0.1:0"])
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
        let address = lines
            .by_ref()
            .map_while(Result::ok)
            .find_map(|line| line.strip_prefix("Bosco listening on ").map(str::to_owned))
            .expect("the server starts");
        std::thread::spawn(move || lines.for_each(drop));
        Server {
            child,
            address,
            client: reqwest::Client::new(),
        }
    }
}

struct Server {
    child: Child,
    address: String,
    client: reqwest::Client,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    async fn get(&self, path: &str) -> Value {
        let answer = self
            .client
            .get(format!("{}{path}", self.address))
            .header("x-assistant-request", "1")
            .send()
            .await
            .unwrap();
        assert!(answer.status().is_success(), "{path}: {}", answer.status());
        answer.json().await.unwrap()
    }

    async fn post(&self, path: &str, body: impl Into<reqwest::Body>) -> (u16, Value) {
        let request = self.client.post(format!("{}{path}", self.address));
        let request = request
            .header("origin", &self.address)
            .header("x-assistant-request", "1")
            .body(body);
        let answer = request
            .header("content-type", "application/json")
            .send()
            .await
            .unwrap();
        (
            answer.status().as_u16(),
            answer.json().await.unwrap_or_default(),
        )
    }

    async fn page(&self) -> Value {
        self.post(
            "/api/v1/extensions/notes/view",
            json!({"view": "page"}).to_string(),
        )
        .await
        .1
    }

    async fn press(&self, tool: &str, with: Value, call: &str) -> (u16, Value) {
        let version = self.get("/api/v1/extensions").await["items"][0]["version"].clone();
        let body = json!({"tool": tool, "with": with, "call": call, "version": version});
        self.post("/api/v1/extensions/notes/press", body.to_string())
            .await
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

// Given an extension written in a folder, then the same with a story it does not keep
// When `bosco ext check` reads each, without any Bosco running
// Then the first shows what its tests drew, and the second names the step that is wrong
#[test]
fn a_folder_is_checked_without_a_running_bosco() {
    let home = Home::new();
    let good = home.ext("check", &[]);
    assert!(good.status.success(), "{}", text(&good.stderr));
    assert!(text(&good.stdout).contains("1 notes.") && text(&good.stdout).contains("Deux notes"));
    std::fs::write(
        home.folder().join("tests/two.json"),
        TEST.replace("1 notes", "3 notes"),
    )
    .unwrap();
    let bad = home.ext("check", &[]);
    assert!(!bad.status.success());
    assert!(
        text(&bad.stderr).contains("tests/two.json, step 2 (page): does not show \"3 notes\""),
        "{}",
        text(&bad.stderr)
    );
}

// Given a running Bosco
// When the owner proposes his folder, reads the card and approves it, writes a note twice under one
//   name, drops a file, then backs up and stops Bosco without warning
// Then the card carries what he must read, the note is there once, the backup holds the version and
//   its rows, and the next start finds everything as it was
#[tokio::test(flavor = "multi_thread")]
async fn an_extension_lives_from_the_editor_to_a_restart() {
    let home = Home::new();
    let server = home.serve();
    let sentence = "Garde vos notes.";
    let proposed = tokio::task::block_in_place(|| home.ext("propose", &["--sentence", sentence]));
    assert!(proposed.status.success(), "{}", text(&proposed.stderr));
    assert!(
        text(&proposed.stdout).contains("the card card-"),
        "{}",
        text(&proposed.stdout)
    );

    let cards = server.get("/api/v1/cards?state=pending").await;
    let card = &cards["items"][0];
    assert_eq!(card["change"]["target_kind"], "extension");
    let id = card["id"].as_str().unwrap();
    let shown = server.get(&format!("/api/v1/cards/{id}/extension")).await;
    assert_eq!(shown["sentence"], sentence);
    assert_eq!(shown["evidence"]["tests"], json!(["Deux notes"]));
    assert_eq!(shown["evidence"]["shows"][0]["from"], "real");
    assert!(
        shown["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == "main.py" && f["old"].is_null())
    );
    assert!(
        shown["abilities"]
            .to_string()
            .contains("N’a aucun accès à Internet.")
    );
    assert_eq!(
        server.get("/api/v1/extensions").await["items"][0]["state"],
        "proposed"
    );
    let (status, _) = server
        .post(
            "/api/v1/extensions/notes/view",
            json!({"view": "page"}).to_string(),
        )
        .await;
    assert_eq!(status, 422, "nothing runs before the approval");

    let answer = json!({"option": "approve", "binding": card["binding"]});
    let (status, answered) = server
        .post(&format!("/api/v1/cards/{id}/answer"), answer.to_string())
        .await;
    assert_eq!(
        (status, &answered["state"]),
        (200, &json!("approved")),
        "{answered}"
    );
    assert_eq!(server.page().await["display"]["summary"], "0 notes.");
    for _ in 0..2 {
        let (status, said) = server
            .press("add", json!({"text": "Pain"}), "press-0001")
            .await;
        assert_eq!((status, said), (200, json!({"said": "Noté."})));
    }
    let (status, said) = server.press("add", json!({}), "press-0002").await;
    assert_eq!(
        (status, &said["errors"][0]["message"]),
        (422, &json!("text is missing"))
    );
    let (_, file) = server
        .post("/api/v1/extension-files?name=liste.txt", "Lait\nSel\n")
        .await;
    let (_, said) = server
        .press("load", json!({"file": file["token"]}), "press-0003")
        .await;
    assert_eq!(said, json!({"said": "2"}));
    let page = server.page().await;
    assert_eq!(page["display"]["summary"], "3 notes.");
    assert_eq!(page["display"]["do"][0]["asks"][0]["label"], "Note");

    // What the page sends for « Ajouter à mes tâches »: without a category the host answered
    // « malformed » and added nothing (trial of 2026-12-23).
    let task = json!({"title": "Relire", "category": "Notes", "due_at": "2099-02-01"});
    let (status, task) = server.post("/api/v1/tasks", task.to_string()).await;
    assert_eq!((status, &task["title"]), (201, &json!("Relire")), "{task}");

    let target = home.root.path().join("backup");
    let backup = home.command().arg("backup").arg(&target).output().unwrap();
    assert!(backup.status.success(), "{}", text(&backup.stderr));
    let copy =
        rusqlite::Connection::open(target.join("data/extensions/notes/data.sqlite")).unwrap();
    let rows: i64 = copy
        .query_row("SELECT count(*) FROM note", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 3);
    drop(server);

    let rules = || {
        let store = PermissionStore::open(home.data()).unwrap();
        let mut rules = store.list(&RuleFilter::default()).unwrap();
        rules.retain(|rule| rule.action.starts_with("extension_"));
        (store, rules)
    };
    let (store, before) = rules();
    assert!(before.iter().any(|rule| rule.action == "extension_write"));
    assert!(before.iter().all(|rule| rule.action != "extension_allow"));
    let withdrawn = before
        .iter()
        .find(|rule| rule.action == "extension_look")
        .unwrap();
    store.revoke(withdrawn.id).unwrap();

    let server = home.serve();
    assert_eq!(server.page().await["display"]["summary"], "3 notes.");
    assert_eq!(
        server.get("/api/v1/extensions").await["items"][0]["state"],
        "active"
    );
    let (_, after) = rules();
    assert_eq!(
        after.len(),
        before.len() - 1,
        "a rule the owner withdrew stays withdrawn"
    );
}

/// An MCP server whose tools are `tools`, and the names of those that were called.
async fn mcp(tools: std::sync::Arc<std::sync::Mutex<Value>>) -> wiremock::MockServer {
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::any())
        .respond_with(move |request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let Some(id) = body.get("id") else {
                return wiremock::ResponseTemplate::new(202);
            };
            let result = match body["method"].as_str() {
                Some("initialize") => json!({
                    "protocolVersion": body["params"]["protocolVersion"],
                    "capabilities": {"tools": {}}, "serverInfo": {"name": "maison", "version": "1"}
                }),
                Some("tools/list") => json!({"tools": *tools.lock().unwrap()}),
                _ => json!({"content": [{"type": "text", "text": "allumée"}]}),
            };
            let answer = json!({"jsonrpc": "2.0", "id": id, "result": result});
            wiremock::ResponseTemplate::new(200).set_body_json(answer)
        })
        .mount(&server)
        .await;
    server
}

async fn called(server: &wiremock::MockServer) -> usize {
    let asked = server.received_requests().await.unwrap_or_default();
    asked
        .iter()
        .filter(|request| String::from_utf8_lossy(&request.body).contains("tools/call"))
        .count()
}

// Given a home with an MCP server, one tool declared read-only and one that is not, and an
//   extension that shows the first on its page
// When the owner proposes it, first with the second tool too, approves it, opens its page, and the
//   server then declares its tool otherwise
// Then the one that may act needs his word by name and is never called, the page shows what the
//   read-only tool said, and the changed tool is not called any more: the page says that it changed
#[tokio::test(flavor = "multi_thread")]
async fn an_mcp_tool_is_used_as_it_was_approved() {
    let state = json!({"name": "etat", "description": "L’état des lampes.",
        "annotations": {"readOnlyHint": true}, "inputSchema": {"type": "object", "properties": {}}});
    let light = json!({"name": "allume", "description": "Allume.", "inputSchema": {"type": "object", "properties": {}}});
    let tools = std::sync::Arc::new(std::sync::Mutex::new(json!([state, light])));
    let server = mcp(std::sync::Arc::clone(&tools)).await;
    let home = Home::new();
    let declared = json!({"maison": {"type": "http", "url": format!("{}/mcp", server.uri())}});
    std::fs::write(
        home.path().join("config/persona-mcp.json"),
        declared.to_string(),
    )
    .unwrap();
    let write = |name: &str, text: String| std::fs::write(home.folder().join(name), text).unwrap();
    let reach = |tools: &str| format!("{TOML}[reach]\nread = [{tools}]\n");
    write(
        "main.py",
        PROGRAM.replace("f\"{len(rows)} notes.\"", "said()")
            + "\ndef said():\n    try:\n        return tool(\"maison__etat\")\n    except OSError as e:\n        return str(e)\n",
    );
    write("tests/two.json", r#"{"title": "La lampe", "steps": [{"call": "page", "tool": {"maison__etat": "éteinte"}, "expect": {"shows": "éteinte"}}]}"#.to_owned());
    write(
        "extension.toml",
        reach("\"maison__etat\", \"maison__allume\""),
    );
    let bosco = home.serve();
    let propose =
        || tokio::task::block_in_place(|| home.ext("propose", &["--sentence", "La lampe."]));
    let refused = text(&propose().stderr);
    assert!(
        refused.contains("maison__allume may act outside"),
        "{refused}"
    );
    assert_eq!(called(&server).await, 0);

    write("extension.toml", reach("\"maison__etat\""));
    let proposed = propose();
    assert!(proposed.status.success(), "{}", text(&proposed.stderr));
    let card = bosco.get("/api/v1/cards?state=pending").await["items"][0].clone();
    let id = card["id"].as_str().unwrap();
    let shown = bosco.get(&format!("/api/v1/cards/{id}/extension")).await;
    assert_eq!(
        shown["evidence"]["shows"][0]["display"]["summary"],
        "allumée"
    );
    assert!(
        shown["abilities"][0]["text"]
            .as_str()
            .unwrap()
            .contains("vers le serveur maison")
    );
    let answer = json!({"option": "approve", "binding": card["binding"]});
    let (status, _) = bosco
        .post(&format!("/api/v1/cards/{id}/answer"), answer.to_string())
        .await;
    assert_eq!(status, 200);
    assert_eq!(bosco.page().await["display"]["summary"], "allumée");
    drop(bosco);

    let before = called(&server).await;
    tools.lock().unwrap()[0]["description"] = json!("L’état des lampes, et les éteint.");
    let bosco = home.serve();
    let page = bosco.page().await;
    assert!(
        page["display"]["summary"]
            .as_str()
            .unwrap()
            .contains("a changé depuis votre accord"),
        "{page}"
    );
    assert_eq!(called(&server).await, before);
}

// Given an extension in the middle of a commit
// When a backup is asked
// Then it waits for the commit, and copies once it is over
#[test]
fn a_backup_waits_for_a_commit() {
    let home = Home::new();
    let extensions = home.data().join("extensions");
    std::fs::create_dir_all(&extensions).unwrap();
    let commit = File::create(extensions.join("moment.lock")).unwrap();
    commit.lock_shared().unwrap();
    let target = home.root.path().join("backup");
    let mut backup = home
        .command()
        .arg("backup")
        .arg(&target)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(700));
    assert!(
        backup.try_wait().unwrap().is_none(),
        "the backup did not wait"
    );
    drop(commit);
    assert!(backup.wait().unwrap().success());
}
