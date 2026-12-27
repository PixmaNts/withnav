//! An extension through the real program: written in the owner's editor, proposed to a running
//! Bosco, approved, used, backed up, and found again after a restart.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use withnav_harness::permission::rules::RuleFilter;
use withnav_harness::permission::store::PermissionStore;

#[path = "support/eventually.rs"]
mod eventually;
#[path = "support/personas.rs"]
mod support;
#[path = "support/vault.rs"]
mod vault;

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
        vault::write_key(&home.root.path().join("vault-key/key"), 7);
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
        // The key of this home's own vault, never a real one.
        command.env(
            assistant::vault::KEY_FILE_ENV,
            self.root.path().join("vault-key/key"),
        );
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

    async fn put(&self, path: &str, body: &Value) -> (u16, Value) {
        let request = self.client.put(format!("{}{path}", self.address));
        let request = request
            .header("origin", &self.address)
            .header("x-assistant-request", "1")
            .header("content-type", "application/json")
            .body(body.to_string());
        let answer = request.send().await.unwrap();
        (
            answer.status().as_u16(),
            answer.json().await.unwrap_or_default(),
        )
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

    /// The app's proposal that waits, as the page reads it.
    async fn proposed(&self) -> Value {
        let waiting = self.get("/api/v1/proposals").await;
        let all = waiting["proposals"].as_array().unwrap();
        let id = all.iter().find(|one| one["kind"] == "app");
        let id = id.unwrap_or_else(|| panic!("{waiting}"))["id"]
            .as_str()
            .unwrap();
        self.get(&format!("/api/v1/proposals/{id}")).await
    }

    async fn answer_app(&self, read: &Value, choice: &str) -> (u16, Value) {
        let path = format!("/api/v1/proposals/{}/answer", read["id"].as_str().unwrap());
        let answer = json!({"shown": read["shown"], "choice": choice});
        self.post(&path, answer.to_string()).await
    }

    /// He reads the app's proposal that waits and accepts it, leaving what the trials read aside
    /// when it offers that too.
    async fn accept_app(&self) {
        let read = self.proposed().await;
        let choices = read["choices"].as_array().unwrap();
        let plain = choices.iter().any(|one| one["id"] == "approve");
        let choice = if plain { "approve" } else { "approve_tried" };
        let (status, said) = self.answer_app(&read, choice).await;
        assert_eq!(status, 204, "{said}");
    }

    /// The owner accepts the workflow waiting on his page; the proposal as he read it. `said` is
    /// what the tool that proposed it answered.
    async fn accept_workflow(&self, said: &str) -> Value {
        let waiting = self.get("/api/v1/proposals").await;
        let id = waiting["proposals"][0]["id"].as_str();
        let path = format!(
            "/api/v1/proposals/{}",
            id.unwrap_or_else(|| panic!("{said}"))
        );
        let shown = self.get(&path).await;
        let answer = json!({"shown": shown["shown"], "choice": "accept"});
        let (status, answered) = self
            .post(&format!("{path}/answer"), answer.to_string())
            .await;
        assert_eq!(status, 204, "{answered}");
        shown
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

// Given an extension with a note, removed with its data kept
// When the home is backed up, restored elsewhere and served
// Then the restored Bosco lists the data set aside, gives its rows, and erases it only when asked
#[tokio::test(flavor = "multi_thread")]
async fn data_set_aside_is_kept_by_a_backup_and_managed_over_http() {
    let home = Home::new();
    let server = home.serve();
    let proposed = tokio::task::block_in_place(|| home.ext("propose", &["--sentence", "Notes."]));
    assert!(proposed.status.success(), "{}", text(&proposed.stderr));
    approved(&home, &server).await;
    server
        .press("add", json!({"text": "Pain"}), "press-0001")
        .await;
    let (status, _) = server.post("/api/v1/extensions/notes/removal", "").await;
    assert_eq!(status, 201);
    server.accept_app().await;
    let target = home.root.path().join("backup");
    let backup = home.command().arg("backup").arg(&target).output().unwrap();
    assert!(backup.status.success(), "{}", text(&backup.stderr));
    drop(server);
    std::fs::remove_dir_all(home.path()).unwrap();
    let restored = Command::new(BIN)
        .arg("restore")
        .arg(&target)
        .arg("--home")
        .arg(home.path())
        .env_remove("BOSCO_HOME")
        .output()
        .unwrap();
    assert!(restored.status.success(), "{}", text(&restored.stderr));

    let server = home.serve();
    let all = server.get("/api/v1/extensions-aside").await;
    let item = &all["items"][0];
    assert_eq!(
        (&item["id"], &item["title"], &item["tables"], &item["state"]),
        (
            &json!("notes"),
            &json!("Notes"),
            &json!([["note", 1]]),
            &json!("none")
        ),
        "{all}"
    );
    let at = format!(
        "/api/v1/extensions-aside/{}",
        item["folder"].as_str().unwrap()
    );
    let table = server
        .client
        .get(format!("{}{at}/export/note", server.address))
        .header("x-assistant-request", "1")
        .send()
        .await
        .unwrap();
    assert!(table.text().await.unwrap().contains("\"Pain\""));
    let (status, said) = server.post(&format!("{at}/restore"), "").await;
    assert_eq!(status, 201, "{said}");
    let (status, _) = server.post(&format!("{at}/erase"), "").await;
    assert_eq!(status, 204);
    let all = server.get("/api/v1/extensions-aside").await;
    assert_eq!(all["items"], json!([]));
}

// Given a new version that empties the notes, proposed twice and read with one note
// When the replaced proposal is answered, then the newest after a second note was written
// Then neither installs anything; read again, it counts both notes and is accepted
#[tokio::test(flavor = "multi_thread")]
async fn an_app_proposal_is_accepted_only_as_it_is_now() {
    let home = Home::new();
    let server = home.serve();
    let propose = || {
        let done = tokio::task::block_in_place(|| home.ext("propose", &["--sentence", "Notes."]));
        assert!(done.status.success(), "{}", text(&done.stderr));
    };
    propose();
    server.accept_app().await;
    server
        .press("add", json!({"text": "Pain"}), "press-0001")
        .await;
    std::fs::write(
        home.folder().join("schema.sql"),
        format!("{SCHEMA}-- step 2\nDELETE FROM note;\n"),
    )
    .unwrap();
    propose();
    let replaced = server.proposed().await;
    propose();
    let (status, said) = server.answer_app(&replaced, "approve").await;
    assert_eq!(status, 409, "{said}");
    let read = server.proposed().await;
    server
        .press("add", json!({"text": "Sel"}), "press-0002")
        .await;
    let (status, said) = server.answer_app(&read, "approve").await;
    assert_eq!((status, &said["code"]), (409, &json!("proposal_changed")));
    assert_eq!(server.page().await["display"]["summary"], "2 notes.");
    let read = server.proposed().await;
    assert!(
        read["app"]["evidence"]["data"]
            .to_string()
            .contains("2 lignes retirées"),
        "{read}"
    );
    let (status, said) = server.answer_app(&read, "approve").await;
    assert_eq!(status, 204, "{said}");
    assert_eq!(server.page().await["display"]["summary"], "0 notes.");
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
// When the owner proposes his folder, reads the proposal and approves it, writes a note twice under one
//   name, drops a file, then backs up and stops Bosco without warning
// Then the proposal carries what he must read, the note is there once, the backup holds the version and
//   its rows, and the next start finds everything as it was
#[tokio::test(flavor = "multi_thread")]
async fn an_extension_lives_from_the_editor_to_a_restart() {
    let home = Home::new();
    let server = home.serve();
    let sentence = "Garde vos notes.";
    let proposed = tokio::task::block_in_place(|| home.ext("propose", &["--sentence", sentence]));
    assert!(proposed.status.success(), "{}", text(&proposed.stderr));
    assert!(
        text(&proposed.stdout).contains("proposed: proposal-"),
        "{}",
        text(&proposed.stdout)
    );

    let read = server.proposed().await;
    assert_eq!(read["target"], "notes");
    let shown = &read["app"];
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

    let (status, answered) = server.answer_app(&read, "approve").await;
    assert_eq!(status, 204, "{answered}");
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
    let personas = home.path().join("config/personas");
    std::fs::create_dir_all(&personas).unwrap();
    let coordinator = include_str!("../assets/personas/coordinator.md").replace(
        "tools:\n",
        "mcp:\n  - server: maison\n    tool: etat\ntools:\n",
    );
    std::fs::write(personas.join("coordinator.md"), coordinator).unwrap();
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
    let read = bosco.proposed().await;
    let shown = &read["app"];
    // Nobody asked him about that tool: a draft of his editor is shown without it.
    assert_eq!(
        shown["evidence"]["withheld"],
        json!(["l’outil « etat » du serveur maison"])
    );
    assert!(
        shown["abilities"][0]["text"]
            .as_str()
            .unwrap()
            .contains("vers le serveur maison")
    );
    let (status, said) = bosco.answer_app(&read, "approve").await;
    assert_eq!(status, 204, "{said}");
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

// ---- what a trial, a view and a conversation may send outside

/// A Bosco with its model, and one conversation of the Coordinator.
struct Talk {
    bosco: Server,
    model: wiremock::MockServer,
    id: String,
    seen: u64,
}

/// A home whose Coordinator is granted `granted` of the `searxng` server behind `mcp`, served with
/// a model that calls whatever tool the owner's message names.
async fn talking(mcp: &wiremock::MockServer, granted: &[&str]) -> (Home, Talk) {
    let granted: Vec<(&str, &str)> = granted.iter().map(|tool| ("searxng", *tool)).collect();
    talking_to(support::declaration(mcp), &granted).await
}

/// [`talking`] with these MCP servers, of which the Coordinator is granted `granted`.
async fn talking_to(servers: Value, granted: &[(&str, &str)]) -> (Home, Talk) {
    let home = Home::new();
    let model = support::scripted_model().await;
    let config = home.path().join("config");
    let write = |name: &str, value: Value| {
        std::fs::write(config.join(name), value.to_string()).unwrap();
    };
    write(
        "models.json",
        json!({
            "providers": {"mock": {"base_url": format!("{}/v1", model.uri()),
                "api_key_env": "BOSCO_TEST_KEY_NEVER_SET", "headers": {},
                "connect_timeout_ms": 2000, "request_timeout_ms": 20000}},
            "models": {"mock/mock-model": {"provider": "mock", "model": "mock-model",
                "reasoning_history": "preserve", "context_window": 128000, "supports_tools": true}}
        }),
    );
    write(
        "config.json",
        json!({"default_agent": assistant::profile::AGENT,
            "agents": {assistant::profile::AGENT: {"model": "mock/mock-model"}}}),
    );
    withnav_harness::provider::auth::set_key(&config, "mock", "test-key").unwrap();
    write("persona-mcp.json", servers);
    let personas = config.join("personas");
    std::fs::create_dir_all(&personas).unwrap();
    for (file, text, tools) in [
        (
            "coordinator.md",
            include_str!("../assets/personas/coordinator.md"),
            granted,
        ),
        (
            "budget.md",
            include_str!("../assets/personas/budget.md"),
            &[("searxng", "theirs")][..],
        ),
    ] {
        let grants: String = tools
            .iter()
            .map(|(server, tool)| format!("  - server: {server}\n    tool: {tool}\n"))
            .collect();
        let text = text.replacen("tools:\n", &format!("mcp:\n{grants}tools:\n"), 1);
        std::fs::write(personas.join(file), text).unwrap();
    }
    let bosco = home.serve();
    let (status, made) = bosco
        .post("/api/v1/personas/coordinator/conversations", "{}")
        .await;
    assert_eq!(status, 200, "{made}");
    let talk = Talk {
        bosco,
        model,
        id: made["session_id"].as_str().unwrap().to_owned(),
        seen: 0,
    };
    (home, talk)
}

impl Talk {
    fn path(&self, below: &str) -> String {
        format!(
            "/api/v1/personas/coordinator/conversations/{}/{below}",
            self.id
        )
    }

    /// The events since the last turn read, up to the next end of a turn.
    async fn turn_end(&mut self) -> Vec<Value> {
        let mut stream = self
            .bosco
            .client
            .get(format!("{}{}", self.bosco.address, self.path("events")))
            .header("last-event-id", self.seen.to_string())
            .send()
            .await
            .unwrap();
        let (mut text, mut events) = (Vec::new(), Vec::new());
        loop {
            let chunk = tokio::time::timeout(Duration::from_secs(40), stream.chunk())
                .await
                .unwrap_or_else(|_| panic!("the turn does not end: {events:?}"))
                .unwrap()
                .expect("the stream stays open");
            text.extend_from_slice(&chunk);
            while let Some(end) = text.windows(2).position(|pair| pair == b"\n\n") {
                let frame = String::from_utf8(text.drain(..end + 2).collect()).unwrap();
                let line = |name: &str| frame.lines().find_map(|line| line.strip_prefix(name));
                if let Some(id) = line("id: ") {
                    self.seen = id.parse().unwrap();
                }
                let Some(data) = line("data: ") else { continue };
                let event: Value = serde_json::from_str(data).unwrap_or_default();
                let ended = event["kind"] == "turn.end";
                events.push(event);
                if ended {
                    return events;
                }
            }
        }
    }

    async fn send(&mut self, text: &str) -> Vec<Value> {
        let body = json!({"content": [{"type": "text", "text": text}]});
        let (status, said) = self
            .bosco
            .post(&self.path("messages"), body.to_string())
            .await;
        assert_eq!(status, 200, "{said}");
        self.turn_end().await
    }

    /// The Coordinator calls `tool`; what the call answered.
    async fn call(&mut self, tool: &str, args: Value) -> String {
        let events = self.send(&format!("call {tool} {args}")).await;
        of(&events, "tool.post_call")
            .first()
            .unwrap_or_else(|| panic!("{events:?}"))
            .to_string()
    }

    /// The owner's yes to the trials of `notes` using a tool that only reads.
    async fn allow_reading(&mut self, tool: &str) {
        let question = format!(
            "Les essais de l’extension « notes » peuvent-ils utiliser l’outil « {tool} » du serveur searxng avec vos données et les fichiers que vous donnez ?"
        );
        let tool = format!("searxng__{tool}");
        self.allow(json!({"id": "notes", "tool": tool, "question": question}))
            .await;
    }

    /// [`Talk::call`] of `extension_allow`, which the owner accepts once.
    async fn allow(&mut self, args: Value) {
        let events = self.send(&format!("call extension_allow {args}")).await;
        let asked = of(&events, "permission.requested")[0].clone();
        let request = asked["request_id"].as_str().unwrap();
        let answer = json!({"kind": "permission", "decision": "allow_once", "call_digest": asked["call_digest"],
            "turn_id": asked["turn_id"]});
        let (status, said) = self
            .bosco
            .post(
                &self.path(&format!("questions/{request}")),
                answer.to_string(),
            )
            .await;
        assert_eq!(status, 200, "{said}");
        let rest = self.turn_end().await;
        let done = of(&rest, "tool.post_call")[0].to_string();
        assert!(done.contains("He agreed"), "{done}");
    }

    async fn write(&mut self, toml: &str, program: &str, call: &str, tool: Value) {
        let step = json!({"call": call, "tool": tool, "expect": {"hides": "Traceback"}});
        let test = json!({"title": "Une page", "steps": [step]});
        let files = json!({"id": "notes", "files": {
            "extension.toml": toml, "main.py": program, "schema.sql": SCHEMA,
            "tests/page.json": test.to_string()}});
        let said = self.call("extension_write", files).await;
        assert!(!said.contains("REFUSED"), "{said}");
    }

    async fn try_it(&mut self, call: &str) -> String {
        self.call("extension_try", json!({"id": "notes", "call": call}))
            .await
    }

    /// The draft is proposed and the owner approves it.
    async fn approve(&mut self) {
        let args = json!({"id": "notes", "sentence": "Des notes."});
        self.call("extension_propose", args).await;
        self.bosco.accept_app().await;
    }
}

fn of<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|event| event["kind"] == kind)
        .map(|event| &event["payload"])
        .collect()
}

/// The manifest of an extension that reads `tools` and these origins, with these tables.
fn manifest(tools: &[&str], fetch: &[&str], more: &str) -> String {
    let list = |all: Vec<String>| all.join(", ");
    let tools = list(tools.iter().map(|t| format!("\"searxng__{t}\"")).collect());
    let fetch = list(fetch.iter().map(|o| format!("\"{o}\"")).collect());
    format!(
        "id = \"notes\"\ntitle = \"Notes\"\napi = 1\n[reach]\nread = [{tools}]\nfetch = [{fetch}]\n\
         [views.page]\nplace = \"bar\"\n{more}"
    )
}

const RING: &str = "[tools.ring]\nlabel = \"Sonner\"\ndescription = \"Fait sonner.\"\n";

/// A page and a button that both use the acting tool, and say what became of it.
const ACTING: &str = r#"
def said():
    try:
        tool("searxng__searxng_web_search", text="lamp")
        return "Envoyé"
    except (OSError, PermissionError) as e:
        return str(e)

def page():
    return {"title": "Notes", "summary": said(), "blocks": [], "do": [{"tool": "ring"}]}

def ring():
    return said()
"#;

// Given an extension in service with a page and a button that both use a tool that acts
// When the page is opened, the Coordinator uses the button and the page in a conversation, a new
//   draft is tried, and at last the owner presses the button
// Then the tool is called once, by his press
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_that_acts_runs_only_on_the_owners_press() {
    let acting = support::SEARCH;
    let mcp = support::mcp_server_changing(&[acting], None).await;
    let (_home, mut talk) = talking(&mcp, &[acting]).await;
    let toml = manifest(&[acting], &[], RING);
    let mocked = json!({format!("searxng__{acting}"): "ok"});
    talk.write(&toml, ACTING, "page", mocked.clone()).await;
    let question = format!(
        "L’outil « {acting} » du serveur searxng peut agir ou modifier à l’extérieur. Si vous approuvez l’extension « notes », elle ne pourra s’en servir que lorsque vous presserez un de ses boutons."
    );
    let tool = format!("searxng__{acting}");
    talk.allow(json!({"id": "notes", "tool": tool, "question": question}))
        .await;
    talk.approve().await;
    let calls = async || support::calls(&mcp).await.len();
    assert_eq!(calls().await, 0, "the proposal's evidence");

    let (_, page) = talk
        .bosco
        .post(
            "/api/v1/extensions/notes/view",
            json!({"view": "page"}).to_string(),
        )
        .await;
    assert!(page.to_string().contains("n’a pas été envoyé"), "{page}");
    assert_eq!(calls().await, 0, "a view");
    for name in ["ring", "page"] {
        let said = talk
            .call("extension_use", json!({"id": "notes", "call": name}))
            .await;
        assert!(said.contains("n’a pas été envoyé"), "{said}");
        assert_eq!(calls().await, 0, "a conversation: {name}");
    }
    let program = format!("{ACTING}\n# again\n");
    talk.write(&toml, &program, "page", mocked).await;
    for name in ["ring", "page"] {
        let said = talk.try_it(name).await;
        assert!(said.contains("n’a pas été envoyé"), "{said}");
        assert_eq!(calls().await, 0, "a trial: {name}");
    }

    let (_, said) = talk.bosco.press("ring", json!({}), "press-0001").await;
    assert_eq!(calls().await, 0, "asked first: {said}");
    let question = format!(
        "/api/v1/questions/{}",
        said["question"]["id"].as_str().unwrap()
    );
    let (status, said) = talk
        .bosco
        .post(&question, json!({"reply": "allow"}).to_string())
        .await;
    assert_eq!((status, &said["said"]), (200, &json!("Envoyé")));
    assert_eq!(calls().await, 1);
}

const BOTH: &str = r#"
def page():
    try:
        tool("searxng__mine", text="lamp")
        said = "lu"
    except (OSError, PermissionError) as e:
        said = str(e)
    return {"title": "Notes", "summary": said, "blocks": [], "do": [{"tool": "ring"}]}

def ring():
    tool("searxng__searxng_web_search", text="lamp")
    return "Envoyé"
"#;

// Given an extension in service whose page reads a tool and whose button acts with another
// When the page is opened and the button pressed, then agreed to, with no rule, under an `ask`
//   rule and under a `deny` rule of the tool used
// Then this is what reaches the server: the table of what the gate lets an app in service do
#[tokio::test(flavor = "multi_thread")]
async fn an_app_in_service_obeys_the_written_rules() {
    use withnav_harness::permission::rules::Effect;
    let acting = support::SEARCH;
    let mcp = support::mcp_server_changing(&[acting, "mine|a"], None).await;
    let (home, mut talk) = talking(&mcp, &[acting, "mine"]).await;
    let toml = manifest(&[acting, "mine"], &[], RING);
    let mocked = json!({"searxng__mine": "ok"});
    talk.write(&toml, BOTH, "page", mocked).await;
    let question = format!(
        "L’outil « {acting} » du serveur searxng peut agir ou modifier à l’extérieur. Si vous approuvez l’extension « notes », elle ne pourra s’en servir que lorsque vous presserez un de ses boutons."
    );
    let tool = format!("searxng__{acting}");
    talk.allow(json!({"id": "notes", "tool": tool, "question": question}))
        .await;
    talk.approve().await;
    let calls = async || support::calls(&mcp).await.len();

    let mut seen = Vec::new();
    for (at, effect) in [None, Some(Effect::Ask), Some(Effect::Deny)]
        .into_iter()
        .enumerate()
    {
        let rules: Vec<i64> = effect
            .into_iter()
            .flat_map(|effect| ["mine", acting].map(|tool| rule(&home, tool, effect)))
            .collect();
        let before = calls().await;
        talk.bosco
            .post(
                "/api/v1/extensions/notes/view",
                json!({"view": "page"}).to_string(),
            )
            .await;
        let read = calls().await - before;
        let call = format!("press-000{at}");
        let (_, said) = talk.bosco.press("ring", json!({}), &call).await;
        if let Some(id) = said["question"]["id"].as_str() {
            let question = format!("/api/v1/questions/{id}");
            let answer = json!({"reply": "allow"}).to_string();
            talk.bosco.post(&question, answer).await;
        }
        seen.push((
            read,
            calls().await - before - read,
            said["question"].is_object(),
        ));
        for id in rules {
            assert!(
                PermissionStore::open(home.data())
                    .unwrap()
                    .revoke(id)
                    .unwrap()
            );
        }
    }
    // With no rule, `ask`, `deny`: reads by the page, sends by the press, whether he was asked.
    assert_eq!(seen, [(1, 1, true), (0, 0, false), (0, 0, false)]);
}

const READERS: &str = r#"
def one(name):
    try:
        tool("searxng__" + name, text="lamp")
        return name + " lu"
    except (OSError, PermissionError) as e:
        return name + " : " + str(e)

def page():
    return {"title": "Notes", "summary": "Bilan", "blocks": [{"type": "list", "items": [{"title": one(n)} for n in NAMES]}]}
"#;

fn refusal(name: &str) -> String {
    format!(
        "Le Coordinateur ne peut pas utiliser l’outil « {name} » du serveur searxng. Vérifiez ses outils"
    )
}

fn rule(home: &Home, tool: &str, effect: withnav_harness::permission::rules::Effect) -> i64 {
    use withnav_harness::permission::rules::{RuleOrigin, RuleScope};
    PermissionStore::open(home.data())
        .unwrap()
        .add(
            &format!("mcp__searxng__{tool}"),
            "*",
            effect,
            RuleScope::Global,
            RuleOrigin::Manual,
        )
        .unwrap()
        .id
}

// Given four read-only tools: one granted to the Coordinator, one only to another persona, one
//   under a `deny` rule and one under an `ask` rule
// When the Coordinator looks at each, then tries a draft that reads all four
// Then only the first is called, and each other is refused in plain words; a rule added after an
//   approval stops the trials of a later draft too
#[tokio::test(flavor = "multi_thread")]
async fn a_look_and_a_trial_read_only_what_the_coordinator_may() {
    use withnav_harness::permission::rules::Effect;
    // The granted one last: after a private read, the same call reaches nothing more.
    let names = ["theirs", "denied", "asked", "mine"];
    let mcp =
        support::mcp_server_changing(&["mine|a", "theirs|b", "denied|c", "asked|d"], None).await;
    let (home, mut talk) = talking(&mcp, &["mine", "denied", "asked"]).await;
    rule(&home, "denied", Effect::Deny);
    rule(&home, "asked", Effect::Ask);
    let calls = async || support::calls(&mcp).await;

    for name in &names[..3] {
        let args = json!({"tool": format!("searxng__{name}"), "args": {"text": "lamp"}});
        let said = talk.call("extension_look", args).await;
        assert!(said.contains(&refusal(name)), "{said}");
    }
    assert_eq!(calls().await, [""; 0]);
    let args = json!({"tool": "searxng__mine", "args": {"text": "lamp"}});
    talk.call("extension_look", args).await;
    assert_eq!(calls().await, ["mine"]);

    let program = READERS.replace("NAMES", &json!(names).to_string());
    let mocked: serde_json::Map<String, Value> = names
        .iter()
        .map(|name| (format!("searxng__{name}"), json!("ok")))
        .collect();
    talk.write(&manifest(&names, &[], ""), &program, "page", mocked.into())
        .await;
    let said = talk.try_it("page").await;
    assert!(said.contains("NOT REACHED"), "{said}");
    assert_eq!(calls().await, ["mine"], "nothing without his yes");
    for name in names {
        talk.allow_reading(name).await;
    }
    let said = talk.try_it("page").await;
    for name in &names[..3] {
        assert!(said.contains(&refusal(name)), "{said}");
    }
    assert!(said.contains("mine lu"), "{said}");
    assert_eq!(calls().await, ["mine", "mine"]);

    let toml = manifest(&["mine"], &[], "");
    let program = READERS.replace("NAMES", r#"["mine"]"#);
    let mocked = json!({"searxng__mine": "ok"});
    talk.write(&toml, &program, "page", mocked.clone()).await;
    talk.approve().await;
    rule(&home, "mine", Effect::Deny);
    let program = format!("{program}\n# again\n");
    talk.write(&toml, &program, "page", mocked).await;
    let before = calls().await.len();
    let said = talk.try_it("page").await;
    assert!(said.contains(&refusal("mine")), "{said}");
    assert_eq!(calls().await.len(), before);
}

// Given a running Bosco whose Coordinator is granted one tool, and the owner who then ticks
//   another for him in Personas
// When the Coordinator looks at it in the same conversation
// Then it is called; a tool that was never granted is refused as before
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_granted_while_bosco_runs_is_usable_at_once() {
    let mcp = support::mcp_server_changing(&["mine|a", "theirs|b", "other|c"], None).await;
    let (_home, mut talk) = talking(&mcp, &["mine"]).await;
    let definition = "/api/v1/personas/coordinator/definition";
    let view = talk.bosco.get(definition).await;
    let groups: Vec<Value> = view["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|group| {
            let granted: Vec<&Value> = group["tools"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|tool| tool["granted"] == true)
                .map(|tool| &tool["name"])
                .collect();
            json!({"group": group["id"], "whole": group["whole"], "granted": granted})
        })
        .collect();
    let edit = json!({
        "revision": view["revision"], "description": view["description"], "role": view["role"],
        "model": view["model"]["configured"], "access": view["access"],
        "root": view["root"]["configured"], "tools": groups,
        "mcp": [{"server": "searxng", "tools": ["mine", "theirs"]}],
    });
    let request = talk
        .bosco
        .client
        .put(format!("{}{definition}", talk.bosco.address))
        .header("origin", &talk.bosco.address)
        .header("x-assistant-request", "1")
        .header("content-type", "application/json");
    let saved = request.body(edit.to_string()).send().await.unwrap();
    assert_eq!(saved.status(), 200, "{}", saved.text().await.unwrap());

    let look = |name: &str| json!({"tool": format!("searxng__{name}"), "args": {"text": "lamp"}});
    let said = talk.call("extension_look", look("theirs")).await;
    assert!(said.contains("lamp"), "{said}");
    let said = talk.call("extension_look", look("other")).await;
    assert!(said.contains(&refusal("other")), "{said}");
    assert_eq!(support::calls(&mcp).await, ["theirs"]);
}

const PRIVATE_THEN_PUBLIC: &str = r#"
def page():
    tool("searxng__mine", text="lamp")
    return {"title": "Notes", "summary": "privé lu / " + fetch("SITE/"), "blocks": []}
"#;

// Given a draft that reads a private tool and an address
// When it is tried before the owner's word, then once he accepted the address, then the tool too
// Then each is reached only after its yes
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_and_an_address_are_reached_only_once_he_accepted_them() {
    let mcp = support::mcp_server_changing(&["mine|a"], None).await;
    let site = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::any())
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_string("bonjour"))
        .mount(&site)
        .await;
    let origin = site.uri();
    let (_home, mut talk) = talking(&mcp, &["mine"]).await;
    let toml = manifest(&["mine"], &[&origin], "");
    let program = PRIVATE_THEN_PUBLIC.replace("SITE", &origin);
    let mocked = json!({"searxng__mine": "ok"});
    talk.write(&toml, &program, "page", mocked).await;
    let hits = async || site.received_requests().await.unwrap_or_default().len();

    let said = talk.try_it("page").await;
    assert!(said.contains("NOT REACHED"), "{said}");
    assert_eq!((hits().await, support::calls(&mcp).await.len()), (0, 0));
    let question = format!(
        "Les essais de l’extension « notes » peuvent-ils joindre {origin} avec vos données ?"
    );
    talk.allow(json!({"id": "notes", "origin": origin, "question": question}))
        .await;
    let said = talk.try_it("page").await;
    assert_eq!((hits().await, support::calls(&mcp).await.len()), (0, 0));
    assert!(said.contains("NOT REACHED"), "{said}");
    talk.allow_reading("mine").await;
    let said = talk.try_it("page").await;
    assert!(said.contains("privé lu / bonjour"), "{said}");
    assert_eq!((hits().await, support::calls(&mcp).await.len()), (1, 1));
}

/// A button that adds a note and says how many there are, after `uses` of a tool.
fn counting(uses: &str) -> String {
    format!(
        r#"
def page():
    return {{"title": "Notes", "summary": "Page", "blocks": [], "do": [{{"tool": "ring"}}]}}

def ring():
    try:
        tool("searxng__{uses}", text="lamp")
    except (OSError, PermissionError) as e:
        pass
    sql("INSERT INTO note(text) VALUES ('x')")
    return f"{{sql('SELECT count(*) AS n FROM note')[0]['n']}} notes"
"#
    )
}

// Given a draft tried once, then replaced by one that uses a tool that acts
// When the Coordinator tries it four times in one turn with the same arguments, each with a new
//   result
// Then the tool is never called and the owner is asked nothing about the repeated call
#[tokio::test(flavor = "multi_thread")]
async fn a_replaced_draft_never_acts_and_new_results_raise_no_question() {
    let acting = support::SEARCH;
    let mcp = support::mcp_server_changing(&["mine|a", acting], None).await;
    let (_home, mut talk) = talking(&mcp, &["mine", acting]).await;
    let mocked = json!({"searxng__mine": "ok"});
    let toml = manifest(&["mine"], &[], RING);
    talk.write(&toml, &counting("mine"), "page", mocked).await;
    talk.allow_reading("mine").await;
    talk.try_it("ring").await;
    assert_eq!(support::calls(&mcp).await, ["mine"]);

    let tool = format!("searxng__{acting}");
    let question = format!(
        "L’outil « {acting} » du serveur searxng peut agir ou modifier à l’extérieur. Si vous approuvez l’extension « notes », elle ne pourra s’en servir que lorsque vous presserez un de ses boutons."
    );
    talk.write(
        &manifest(&[acting], &[], RING),
        &counting(acting),
        "page",
        json!({tool.clone(): "ok"}),
    )
    .await;
    talk.allow(json!({"id": "notes", "tool": tool, "question": question}))
        .await;
    wiremock::Mock::given(wiremock::matchers::body_string_contains("four times"))
        .respond_with(|request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let messages = body["messages"].as_array().cloned().unwrap_or_default();
            let asked = messages.iter().rposition(|m| m["role"] == "user").unwrap();
            let done = messages[asked..]
                .iter()
                .filter(|m| m["role"] == "tool")
                .count();
            if done == 4 || !messages[asked].to_string().contains("four times") {
                return support::text("done");
            }
            let id = format!("again-{done}");
            let args = json!({"id": "notes", "call": "ring"});
            support::call_tools(&[(&id, "extension_try", args)])
        })
        .with_priority(1)
        .mount(&talk.model)
        .await;
    let events = talk.send("try it four times").await;
    assert!(of(&events, "permission.requested").is_empty(), "{events:?}");
    let results = of(&events, "tool.post_call");
    assert_eq!(results.len(), 4, "{results:?}");
    assert!(results[3].to_string().contains("5 notes"), "{results:?}");
    assert_eq!(support::calls(&mcp).await, ["mine"]);
}

/// The owner's bar of pages: kept by the host, so that every device reads the same one.
#[tokio::test]
async fn the_bar_is_kept_by_the_host_and_counts_what_the_program_calls_new() {
    let home = Home::new();
    let toml = TOML.replace("api = 1\n", "api = 1\nicon = \"book\"\ncolor = \"green\"\n");
    std::fs::write(home.folder().join("extension.toml"), toml).unwrap();
    let program = PROGRAM.replace(
        r#"return {"title": "Notes","#,
        r#"return {"new": [r["text"] for r in rows], "title": "Notes","#,
    );
    std::fs::write(home.folder().join("main.py"), program).unwrap();
    let server = home.serve();
    let proposed = home.ext("propose", &["--sentence", "Des notes."]);
    assert!(proposed.status.success(), "{}", text(&proposed.stderr));
    server.accept_app().await;

    let view = server.get("/api/v1/extensions").await["items"][0]["views"][0].clone();
    assert_eq!(
        (&view["icon"], &view["color"]),
        (&json!("book"), &json!("green"))
    );

    let bar = server.get("/api/v1/apps").await;
    assert_eq!((&bar["items"], &bar["looks"]), (&json!([]), &json!({})));
    assert_eq!(bar.get("damaged"), None);

    let badges = || async { server.get("/api/v1/apps/badges").await["badges"].clone() };
    assert_eq!(badges().await, json!({}), "the page was never read");
    server.page().await;
    assert_eq!(badges().await, json!({"notes/page": 0}));
    server
        .press("add", json!({"text": "Lait"}), "press-0001")
        .await;
    server
        .press("add", json!({"text": "Pain"}), "press-0002")
        .await;
    assert_eq!(badges().await, json!({"notes/page": 2}));
    let page = server.page().await;
    assert_eq!(page["new"], json!(["Lait", "Pain"]));
    let seen = json!({"page": "notes/page", "keys": page["new"], "version": page["version"]});
    let other = json!({"page": "notes/page", "keys": page["new"], "version": 0});
    for (body, left) in [(other, 2), (seen, 0)] {
        let (status, _) = server.post("/api/v1/apps/seen", body.to_string()).await;
        assert_eq!((status, badges().await), (204, json!({"notes/page": left})));
    }
    assert_eq!(badges().await, json!({"notes/page": 0}));
    server
        .press("add", json!({"text": "Sel"}), "press-0003")
        .await;
    assert_eq!(badges().await, json!({"notes/page": 1}));

    let write = json!({
        "revision": bar["revision"],
        "items": [{"folder": "f1", "name": "Maison", "pages": ["notes/page", "gone/page"]}],
        "looks": {"notes/page": {"icon": "money", "color": "gold"}},
    });
    let (status, kept) = server.put("/api/v1/apps", &write).await;
    assert_eq!(status, 200, "{kept}");
    assert_ne!(kept["revision"], bar["revision"]);
    assert_eq!(server.get("/api/v1/apps").await, kept);

    // A second device that read before this change is told, and nothing of it is written.
    let (status, stale) = server.put("/api/v1/apps", &write).await;
    assert_eq!((status, &stale["code"]), (409, &json!("apps_changed")));
    for refused in [
        json!([{"page": "a/b"}, {"folder": "f", "name": "F", "pages": ["a/b"]}]),
        json!([{"folder": "f", "name": " ", "pages": []}]),
        json!([{"folder": "f", "name": "F", "pages": []}, {"folder": "f", "name": "G", "pages": []}]),
    ] {
        let write = json!({"revision": kept["revision"], "items": refused, "looks": {}});
        let (status, said) = server.put("/api/v1/apps", &write).await;
        assert_eq!((status, &said["code"]), (400, &json!("invalid")), "{write}");
    }
    let looks = json!({"notes/page": {"icon": "rocket"}});
    let write = json!({"revision": kept["revision"], "items": [], "looks": looks});
    assert_eq!(server.put("/api/v1/apps", &write).await.0, 400);
    assert_eq!(server.get("/api/v1/apps").await, kept);

    let target = home.root.path().join("backup");
    let backup = home.command().arg("backup").arg(&target).output().unwrap();
    assert!(backup.status.success(), "{}", text(&backup.stderr));
    for name in ["apps.json", "apps-seen.json"] {
        assert_eq!(
            std::fs::read(target.join("data").join(name)).unwrap(),
            std::fs::read(home.data().join(name)).unwrap(),
            "{name}"
        );
    }
    drop(server);

    std::fs::write(home.data().join("apps.json"), "{\"items\": [").unwrap();
    let server = home.serve();
    let bar = server.get("/api/v1/apps").await;
    assert_eq!((&bar["items"], &bar["damaged"]), (&json!([]), &json!(true)));
    let write =
        json!({"revision": bar["revision"], "items": [{"page": "notes/page"}], "looks": {}});
    let (status, mended) = server.put("/api/v1/apps", &write).await;
    assert_eq!((status, mended.get("damaged")), (200, None), "{mended}");
    let aside = std::fs::read_to_string(home.data().join("apps.json.damaged")).unwrap();
    assert_eq!(aside, "{\"items\": [");
}

/// Proposes the notes and approves them.
async fn approved(home: &Home, server: &Server) {
    let proposed = home.ext("propose", &["--sentence", "Des notes."]);
    assert!(proposed.status.success(), "{}", text(&proposed.stderr));
    server.accept_app().await;
}

/// The two documents of the bar are bounded, mean one thing, and never forget more than they must.
#[tokio::test]
async fn what_is_kept_of_the_bar_is_bounded_and_unambiguous() {
    let home = Home::new();
    let program = PROGRAM.replace(
        r#"return {"title": "Notes","#,
        r#"return {"new": ["a", "b"], "title": "Notes","#,
    );
    std::fs::write(home.folder().join("main.py"), program).unwrap();
    let server = home.serve();
    approved(&home, &server).await;
    server.page().await;

    let bar = server.get("/api/v1/apps").await;
    for items in [
        json!([{"page": "a/b", "colour": "red"}]),
        json!([{"page": "a/b", "folder": "f", "name": "F", "pages": []}]),
        json!([{"page": "a/b"}, {"folder": "a/b", "name": "F", "pages": []}]),
    ] {
        let write = json!({"revision": bar["revision"], "items": items, "looks": {}});
        let (status, _) = server.put("/api/v1/apps", &write).await;
        assert_eq!(status, 400, "{write}");
    }
    assert_eq!(server.get("/api/v1/apps").await, bar);

    let badge =
        || async { server.get("/api/v1/apps/badges").await["badges"]["notes/page"].clone() };
    let version = server.page().await["version"].clone();
    let seen = |keys: Value| {
        let body = json!({"page": "notes/page", "keys": keys, "version": version}).to_string();
        let server = &server;
        async move { server.post("/api/v1/apps/seen", body).await.0 }
    };
    // Five hundred pages that are gone: they are forgotten before one that is there.
    let gone: serde_json::Map<String, Value> = (0..499)
        .map(|n| (format!("gone-{n}/page"), json!(["a"])))
        .chain([("z-gone/page".to_owned(), json!(["a"]))])
        .collect();
    let file = home.data().join("apps-seen.json");
    std::fs::write(&file, Value::Object(gone).to_string()).unwrap();
    assert_eq!(seen(json!(["a", "b"])).await, 204);
    assert_eq!(badge().await, json!(0));
    let kept: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(kept, json!({"notes/page": ["a", "b"]}));

    let large = |bytes: usize, text: &str| format!("{text}{}", " ".repeat(bytes));
    let layout = large(2 << 20, r#"{"items": [], "looks": {}}"#);
    std::fs::write(home.data().join("apps.json"), &layout).unwrap();
    let seen_file = large(9 << 20, r#"{"notes/page": ["a", "b"]}"#);
    std::fs::write(home.data().join("apps-seen.json"), &seen_file).unwrap();
    drop(server);
    let server = home.serve();
    let bar = server.get("/api/v1/apps").await;
    assert_eq!((&bar["items"], &bar["damaged"]), (&json!([]), &json!(true)));
    assert_eq!(
        server.get("/api/v1/apps/badges").await["badges"]["notes/page"],
        json!(2),
        "what cannot be read is not seen"
    );
    let write = json!({"revision": bar["revision"], "items": [], "looks": {}});
    assert_eq!(server.put("/api/v1/apps", &write).await.0, 200);
    let version = server.page().await["version"].clone();
    let body = json!({"page": "notes/page", "keys": ["a"], "version": version}).to_string();
    assert_eq!(server.post("/api/v1/apps/seen", body).await.0, 204);
    for (name, old) in [("apps.json", layout), ("apps-seen.json", seen_file)] {
        let aside = std::fs::read_to_string(home.data().join(format!("{name}.damaged"))).unwrap();
        assert!(aside == old, "{name}");
    }
}

// Given an extension whose rendez-vous calls a tool that acts, in `before` and in `after`
// When it is tried in a conversation, approved and launched by the owner
// Then the tool is never called
#[tokio::test(flavor = "multi_thread")]
async fn a_rendez_vous_never_calls_a_tool_that_acts() {
    let acting = support::SEARCH;
    let mcp = support::mcp_server_changing(&[acting], None).await;
    let (_home, mut talk) = talking(&mcp, &[acting]).await;
    let meeting = "[meetings.digest]\ntitle = \"Veille\"\nat = \"07:30\"\nbefore = \"gather\"\nafter = \"publish\"\n";
    let toml = manifest(&[acting], &[], &format!("{RING}{meeting}"));
    let program = format!(
        "{ACTING}\ndef gather():\n    return said()\n\ndef publish(seen, answer, trouble):\n    said()\n"
    );
    let mocked = json!({format!("searxng__{acting}"): "ok"});
    talk.write(&toml, &program, "page", mocked).await;
    let tool = format!("searxng__{acting}");
    let question = format!(
        "L’outil « {acting} » du serveur searxng peut agir ou modifier à l’extérieur. Si vous approuvez l’extension « notes », elle ne pourra s’en servir que lorsque vous presserez un de ses boutons."
    );
    talk.allow(json!({"id": "notes", "tool": tool, "question": question}))
        .await;
    let said = talk.try_it("digest").await;
    assert!(said.contains("publié dans les données d’essai"), "{said}");
    talk.approve().await;
    let (status, answered) = talk
        .bosco
        .post(
            "/api/v1/extensions/notes/meeting",
            json!({"name": "digest", "action": "run"}).to_string(),
        )
        .await;
    assert_eq!(status, 204, "{answered}");
    for _ in 0..300 {
        let list = talk.bosco.get("/api/v1/extensions").await;
        let meeting = &list["items"][0]["meetings"][0];
        if meeting["running"] == false && meeting["published_at"].is_string() {
            assert_eq!(support::calls(&mcp).await.len(), 0);
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the rendez-vous never ended");
}

#[path = "host_extension_files/mod.rs"]
mod files;

#[path = "host_extension_acting/mod.rs"]
mod acting;

#[path = "host_extension_send/mod.rs"]
mod sending;

#[path = "host_extension_workflow/mod.rs"]
mod workflows;

#[path = "host_extension_research/mod.rs"]
mod research;

#[path = "host_extension_page/mod.rs"]
mod page;

// Given an approved extension whose header names a secret
// When the owner deletes that secret
// Then it is refused naming the extension until confirmed
#[tokio::test(flavor = "multi_thread")]
async fn a_secret_an_extension_names_is_deleted_on_confirmation_only() {
    let mcp = support::mcp_server_changing(&[support::SEARCH], None).await;
    let (_home, mut talk) = talking(&mcp, &[support::SEARCH]).await;
    let secret = "/api/v1/admin/secrets/meteo";
    let owner = |method: reqwest::Method, path: &str| {
        talk.bosco
            .client
            .request(method, format!("{}{path}", talk.bosco.address))
            .header("origin", &talk.bosco.address)
            .header("x-assistant-request", "1")
    };
    let value = owner(reqwest::Method::PUT, secret)
        .header("content-type", "application/json")
        .body(json!({"value": "cle"}).to_string());
    assert!(value.send().await.unwrap().status().is_success());
    let header = "[reach.headers.\"https://api.example.org\"]\nX-Key = \"{secret:meteo}\"\n";
    let toml = manifest(&[], &["https://api.example.org"], header);
    let program =
        "def page():\n    return {\"title\": \"Notes\", \"summary\": \"ok\", \"blocks\": []}\n";
    talk.write(&toml, program, "page", json!({})).await;
    talk.approve().await;

    let owner = |method: reqwest::Method, path: &str| {
        talk.bosco
            .client
            .request(method, format!("{}{path}", talk.bosco.address))
            .header("origin", &talk.bosco.address)
            .header("x-assistant-request", "1")
    };
    let refused = owner(reqwest::Method::DELETE, secret).send().await.unwrap();
    assert_eq!(refused.status(), 409);
    let refused: Value = refused.json().await.unwrap();
    assert_eq!(refused["errors"][0]["code"], "extension", "{refused}");
    assert_eq!(refused["errors"][0]["message"], "Notes", "{refused}");
    let confirmed = format!("{secret}?confirm=true");
    let deleted = owner(reqwest::Method::DELETE, &confirmed)
        .send()
        .await
        .unwrap();
    assert!(deleted.status().is_success());
}
