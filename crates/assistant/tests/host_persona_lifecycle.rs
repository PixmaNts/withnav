//! The owner names, pauses and deletes whole personas through the web host's router: what a
//! pause refuses, what a deletion erases and what it never touches, over real files, real
//! conversation databases and restarts. Every directory is temporary and no port but the
//! scripted model's is opened.

use std::path::{Path, PathBuf};
use std::time::Duration;

use assistant::AssistantDirs;
use assistant::grants::Presence;
use assistant::pairing::PairingStore;
use assistant::persona_host::PersonaHost;
use assistant::personas::{BUILTIN, Persona};
use assistant::profile;
use assistant::web::{Conversations, HostConfig, HostState, router};
use assistant_engine::Engine;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer};

#[path = "support/personas.rs"]
mod support;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const ORIGIN: &str = "http://127.0.0.1:8711";
const NOTES: &str =
    "---\ndescription: Keeps notes\nmemory: true\n---\nYou keep the owner's notes.\n";

struct Host {
    _root: tempfile::TempDir,
    dirs: AssistantDirs,
    personas: PersonaHost,
    engine: Engine,
    app: Router,
    cookie: String,
    provider: MockServer,
    /// What the start said about deletions, on the last restart.
    report: Vec<String>,
}

fn now_ms() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap()
}

impl Host {
    /// A host serving the built-in personas and `notes`, whose model answers `done`.
    async fn new() -> Self {
        Self::with(support::scripted_model().await, &[("notes.md", NOTES)]).await
    }

    async fn with(provider: MockServer, definitions: &[(&str, &str)]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(&root.path().join("assistant")).unwrap();
        dirs.create().unwrap();
        let models = json!({
            "providers": {"mock": {
                "base_url": format!("{}/v1", provider.uri()),
                "api_key_env": "ASSISTANT_TEST_KEY_NEVER_SET", "headers": {},
                "connect_timeout_ms": 2000, "request_timeout_ms": 20000
            }},
            "models": {"mock/mock-model": {"provider": "mock", "model": "mock-model",
                "reasoning_history": "preserve", "context_window": 128000, "supports_tools": true}}
        });
        let config = json!({"default_agent": profile::AGENT,
            "agents": {profile::AGENT: {"model": "mock/mock-model"}}});
        std::fs::write(dirs.models_path(), models.to_string()).unwrap();
        std::fs::write(dirs.config_dir.join("config.json"), config.to_string()).unwrap();
        withnav_harness::provider::auth::set_key(&dirs.config_dir, "mock", "test-key").unwrap();
        for (name, text) in definitions {
            let text = text.replace("{root}", &root.path().display().to_string());
            std::fs::write(dirs.personas_dir.join(name), text).unwrap();
        }
        let code = PairingStore::open(&dirs.browser_db())
            .unwrap()
            .mint_code(now_ms())
            .unwrap();
        let mut host = Self::start(root, dirs, provider, String::new()).await;
        let (_, response) = host
            .send(
                "POST",
                "/api/v1/pair/exchange",
                &json!({ "code": code }),
                &[("origin", ORIGIN)],
            )
            .await;
        let cookie = response[header::SET_COOKIE].to_str().unwrap();
        host.cookie = cookie.split_once("; ").unwrap().0.to_owned();
        host
    }

    /// Starts as `assistant serve` does: the deletions a previous host confirmed are finished
    /// once the engine is open and before any persona is served.
    async fn start(
        root: tempfile::TempDir,
        dirs: AssistantDirs,
        provider: MockServer,
        cookie: String,
    ) -> Self {
        let mut engine = Engine::open(dirs.engine_db());
        for _ in 0..100 {
            if !matches!(engine, Err(assistant_engine::EngineError::InUse(_))) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            engine = Engine::open(dirs.engine_db());
        }
        let engine = engine.unwrap();
        let report = assistant::persona_lifecycle::finish_deletions(&dirs, &engine).await;
        let personas = PersonaHost::start(&dirs, None, &engine, Presence::Owner).unwrap();
        let config = HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: None,
        };
        let state = HostState::new(engine.clone(), dirs.browser_db(), TOKEN.into(), &config)
            .unwrap()
            .with_conversations(Conversations::from_host(&personas));
        Self {
            _root: root,
            dirs,
            personas,
            engine,
            app: router(state),
            cookie,
            provider,
            report,
        }
    }

    async fn restart(self) -> Self {
        let (root, dirs, provider, cookie) = self.stop().await;
        Self::start(root, dirs, provider, cookie).await
    }

    async fn stop(self) -> (tempfile::TempDir, AssistantDirs, MockServer, String) {
        self.personas.close().await;
        let Self {
            _root,
            dirs,
            personas,
            engine,
            app,
            cookie,
            provider,
            ..
        } = self;
        drop((app, personas, engine));
        (_root, dirs, provider, cookie)
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        body: &Value,
        headers: &[(&str, &str)],
    ) -> ((StatusCode, Value), axum::http::HeaderMap) {
        let mut request = Request::builder().method(method).uri(path);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let body = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        let response = self
            .app
            .clone()
            .oneshot(request.body(Body::from(body)).unwrap())
            .await
            .unwrap();
        let (status, headers) = (response.status(), response.headers().clone());
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        ((status, body), headers)
    }

    async fn read(&self, path: &str) -> (StatusCode, Value) {
        self.send("GET", path, &Value::Null, &[("cookie", &self.cookie)])
            .await
            .0
    }

    async fn owner(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        self.send(
            method,
            path,
            &body,
            &[
                ("cookie", &self.cookie),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
                ("content-type", "application/json"),
            ],
        )
        .await
        .0
    }

    async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        self.owner("POST", path, body).await
    }

    async fn listed(&self) -> Vec<Value> {
        self.read("/api/v1/personas").await.1["personas"]
            .as_array()
            .unwrap()
            .clone()
    }

    async fn entry(&self, id: &str) -> Option<Value> {
        self.listed().await.into_iter().find(|p| p["id"] == id)
    }

    async fn converse(&self, persona: &str) -> String {
        let (status, body) = self
            .post(
                &format!("/api/v1/personas/{persona}/conversations"),
                json!({}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["session_id"].as_str().unwrap().to_owned()
    }

    async fn say(&self, persona: &str, id: &str, text: &str) -> (StatusCode, Value) {
        self.post(
            &format!("/api/v1/personas/{persona}/conversations/{id}/messages"),
            json!({"content": [{"type": "text", "text": text}]}),
        )
        .await
    }

    /// Waits until conversation `id` of `persona` stored `count` ended turns.
    async fn ended(&self, persona: &str, id: &str, count: i64) {
        let path = self.history(persona);
        for _ in 0..400 {
            let ended: i64 = rusqlite::Connection::open(&path)
                .unwrap()
                .query_row(
                    "SELECT count(*) FROM events WHERE session_id=?1 AND kind='turn.end'",
                    [id],
                    |r| r.get(0),
                )
                .unwrap();
            if ended >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{count} turns of {persona} did not end");
    }

    fn history(&self, persona: &str) -> PathBuf {
        self.dirs.data_dir.join(format!("personas/{persona}.db"))
    }

    fn folder(&self, persona: &str) -> PathBuf {
        self.dirs.persona_roots.join(persona)
    }

    fn definition(&self, persona: &str) -> PathBuf {
        self.dirs.personas_dir.join(format!("{persona}.md"))
    }

    fn marker(&self, persona: &str) -> PathBuf {
        self.dirs.personas_dir.join(format!("{persona}.deleted"))
    }

    async fn task(&self, title: &str, persona: &str) -> String {
        let (status, body) = self
            .post(
                "/api/v1/tasks",
                json!({"title": title, "category": "c", "assignee": format!("persona:{persona}")}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["id"].as_str().unwrap().to_owned()
    }

    /// Reads what deleting `persona` does, confirms it as the page does and returns the answer.
    async fn delete(&self, persona: &str) -> (StatusCode, Value) {
        let path = format!("/api/v1/personas/{persona}/deletion");
        let (status, shown) = self.read(&path).await;
        assert_eq!(status, StatusCode::OK, "{shown}");
        self.post(
            &path,
            json!({"confirm": persona, "folder": shown["folder"]["path"]}),
        )
        .await
    }

    async fn change(&self, persona: &str) -> Option<Value> {
        let (status, body) = self.read("/api/v1/persona-changes").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|change| change["persona"] == persona)
            .cloned()
    }

    fn facts(&self, persona: &str) -> i64 {
        rusqlite::Connection::open(self.dirs.data_dir.join("withnav.db"))
            .unwrap()
            .query_row(
                "SELECT count(*) FROM memory_versions v JOIN memory_items i ON i.id=v.item_id
                 WHERE i.scope_ref=?1",
                [format!("assistant-persona:{persona}")],
                |r| r.get(0),
            )
            .unwrap()
    }
}

/// The editable fields of a definition view, on its revision.
fn edit_of(view: &Value) -> Value {
    let tools: Vec<Value> = view["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| {
            json!({"group": g["id"], "whole": g["whole"], "granted": g["tools"].as_array().unwrap()
            .iter().filter(|t| t["granted"] == true).map(|t| &t["name"]).collect::<Vec<_>>()})
        })
        .collect();
    json!({"revision": view["revision"], "description": view["description"], "role": view["role"],
        "model": view["model"]["configured"], "access": view["access"],
        "root": view["root"]["configured"], "tools": tools, "mcp": []})
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A model whose every answer takes two seconds.
async fn slow_model() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(support::text("done").set_delay(Duration::from_secs(2)))
        .mount(&server)
        .await;
    server
}

// Given a persona with a conversation
// When the owner pauses it, writes to it, reads it, restarts, then resumes it
// Then the list says it is paused, a new message or conversation is refused with the reason and
//   reaches no model, its conversations stay readable, the pause outlives the restart, and the
//   resume delivers again; a bearer cannot pause, and an unknown persona is not found
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_persona_refuses_new_messages_and_stays_readable() {
    let host = Host::new().await;
    let id = host.converse("notes").await;
    assert_eq!(host.say("notes", &id, "Bonjour").await.0, StatusCode::OK);
    host.ended("notes", &id, 1).await;
    assert_eq!(host.entry("notes").await.unwrap(), json!({"id": "notes"}));
    let bearer = [("authorization", &*format!("Bearer {TOKEN}"))];
    let ((status, _), _) = host
        .send(
            "POST",
            "/api/v1/personas/notes/pause",
            &Value::Null,
            &bearer,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        host.post("/api/v1/personas/nobody/pause", Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    for _ in 0..2 {
        let paused = host.post("/api/v1/personas/notes/pause", Value::Null).await;
        assert_eq!(
            paused,
            (
                StatusCode::OK,
                json!({"persona": "notes", "paused": true, "released_runs": 0})
            )
        );
    }
    let host = host.restart().await;
    assert_eq!(
        host.entry("notes").await.unwrap(),
        json!({"id": "notes", "paused": true})
    );
    let before = support::model_requests(&host.provider).await.len();
    let resumed = host
        .post(
            "/api/v1/personas/notes/conversations",
            json!({"resume": id}),
        )
        .await;
    assert_eq!(
        resumed.0,
        StatusCode::OK,
        "reading reopens it: {}",
        resumed.1
    );
    for refused in [
        host.say("notes", &id, "Encore").await,
        host.post("/api/v1/personas/notes/conversations", json!({}))
            .await,
    ] {
        assert_eq!(refused.0, StatusCode::CONFLICT, "{}", refused.1);
        assert_eq!(refused.1["code"], "persona_paused");
        assert!(
            refused.1["errors"][0]["message"]
                .as_str()
                .unwrap()
                .contains("paused")
        );
    }
    assert_eq!(support::model_requests(&host.provider).await.len(), before);
    let (status, list) = host.read("/api/v1/personas/notes/conversations").await;
    assert_eq!(
        (status, list["sessions"].as_array().unwrap().len()),
        (StatusCode::OK, 1)
    );
    // Another persona is not concerned.
    let budget = host.converse("budget").await;
    assert_eq!(
        host.say("budget", &budget, "Bonjour").await.0,
        StatusCode::OK
    );

    let resumed = host
        .post("/api/v1/personas/notes/resume", Value::Null)
        .await;
    assert_eq!(resumed.1["paused"], false);
    assert_eq!(host.entry("notes").await.unwrap(), json!({"id": "notes"}));
    assert_eq!(host.say("notes", &id, "Encore").await.0, StatusCode::OK);
    host.ended("notes", &id, 2).await;
    host.personas.close().await;
}

// Given a turn of a persona still waiting for its model
// When the owner pauses the persona
// Then the turn ends with its answer
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_lets_the_running_turn_end() {
    let host = Host::with(slow_model().await, &[("notes.md", NOTES)]).await;
    let id = host.converse("notes").await;
    host.say("notes", &id, "Bonjour").await;
    let (status, _) = host.post("/api/v1/personas/notes/pause", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    host.ended("notes", &id, 1).await;
    let outcome: String = rusqlite::Connection::open(host.history("notes"))
        .unwrap()
        .query_row(
            "SELECT envelope FROM events WHERE session_id=?1 AND kind='turn.end'",
            [&id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(outcome.contains("\"done\""), "{outcome}");
    host.personas.close().await;
}

// Given a persona
// When the owner names it, saves another field without a name, tries unusable names, then blanks it
// Then the name is shown at once and kept in its file, the id, folder and conversations are the
//   same, a refused name writes nothing, and a blank one shows the id again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persona_is_renamed_without_changing_its_id() {
    let host = Host::new().await;
    let path = "/api/v1/personas/notes/definition";
    let conversation = host.converse("notes").await;
    let view = host.read(path).await.1;
    assert_eq!(view["name"], Value::Null);
    let mut edit = edit_of(&view);
    edit["name"] = json!("Carnet d'été");
    let (status, saved) = host.owner("PUT", path, edit).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["name"], "Carnet d'été");
    assert_eq!(
        saved["applied"],
        json!({"now": ["name"], "new_conversations": [], "restart": []})
    );
    assert_eq!(saved["pending_restart"], json!([]));
    assert_eq!(
        host.entry("notes").await.unwrap(),
        json!({"id": "notes", "name": "Carnet d'été"})
    );
    let mut other = edit_of(&saved);
    other["description"] = json!("Garde les notes");
    let (_, saved) = host.owner("PUT", path, other).await;
    assert_eq!(saved["name"], "Carnet d'été", "an absent name is kept");
    let before = std::fs::read(host.definition("notes")).unwrap();
    for name in ["x".repeat(61), "deux\nlignes".into()] {
        let mut edit = edit_of(&saved);
        edit["name"] = json!(name);
        let (status, body) = host.owner("PUT", path, edit).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["errors"][0]["path"], "/name");
    }
    assert_eq!(std::fs::read(host.definition("notes")).unwrap(), before);
    let host = host.restart().await;
    let view = host.read(path).await.1;
    assert_eq!(
        (view["persona"].clone(), view["name"].clone()),
        (json!("notes"), json!("Carnet d'été"))
    );
    assert_eq!(view["root"]["running"], json!(host.folder("notes")));
    assert_eq!(
        host.read(&format!(
            "/api/v1/personas/notes/conversations/{conversation}"
        ))
        .await
        .0,
        StatusCode::OK
    );
    let mut edit = edit_of(&view);
    edit["name"] = json!("  ");
    assert_eq!(host.owner("PUT", path, edit).await.1["name"], Value::Null);
    host.personas.close().await;
}

// Given the owner's form
// When it creates a persona with a displayed name
// Then it is written once, listed as waiting for the restart, and served after it with its name
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_created_persona_waits_for_the_restart_and_says_so() {
    let host = Host::new().await;
    let mut edit = edit_of(&host.read("/api/v1/personas/notes/definition").await.1);
    edit["revision"] = json!("new");
    edit["name"] = json!("Jardinier");
    let (status, created) = host
        .owner("PUT", "/api/v1/personas/jardin/definition", edit)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["pending_restart"], json!(["persona"]));
    assert!(host.entry("jardin").await.is_none());
    assert_eq!(
        host.change("jardin").await.unwrap(),
        json!({"persona": "jardin", "builtin": false, "state": "created"})
    );
    let host = host.restart().await;
    assert_eq!(
        host.entry("jardin").await.unwrap(),
        json!({"id": "jardin", "name": "Jardinier"})
    );
    assert!(host.change("jardin").await.is_none());
    host.personas.close().await;
}

// Given a persona with a conversation, facts (one removed), files, a link out of its folder, a
//   permission rule of its own, open and finished tasks, beside Budget with the same
// When the owner reads what deleting it does, confirms wrongly, then rightly, and restarts
// Then what is shown is what is there; a wrong confirmation changes nothing; once confirmed the
//   persona is gone everywhere while its database, still open, is untouched; the restart erases
//   its conversations, facts, files, rule and definition, never what the link points to nor
//   anything of Budget; its open tasks are the owner's, the finished one keeps its name; and its
//   id can be used again, empty and not paused
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_persona_leaves_nothing_but_its_history() {
    use withnav_harness::permission::rules::{Effect, RuleFilter, RuleOrigin, RuleScope};
    let host = Host::new().await;
    let outside = host._root.path().join("outside");
    write(&outside.join("precious.txt"), "precious");
    for persona in ["notes", "budget"] {
        let id = host.converse(persona).await;
        host.say(persona, &id, "Bonjour").await;
        host.ended(persona, &id, 1).await;
        for text in ["un", "deux"] {
            let (status, _) = host
                .post(
                    &format!("/api/v1/personas/{persona}/memory"),
                    json!({"text": text}),
                )
                .await;
            assert_eq!(status, StatusCode::CREATED);
        }
        write(&host.folder(persona).join("a.txt"), "12345");
        write(&host.folder(persona).join("sub/b.txt"), "678");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, host.folder(persona).join("sub/link")).unwrap();
    }
    let removed = host.read("/api/v1/personas/notes/memory").await.1["facts"][0]["id"].clone();
    host.owner(
        "DELETE",
        &format!(
            "/api/v1/personas/notes/memory/{}",
            removed.as_str().unwrap()
        ),
        Value::Null,
    )
    .await;
    let rules =
        withnav_harness::permission::store::PermissionStore::open(&host.dirs.data_dir).unwrap();
    for persona in ["notes", "budget"] {
        rules
            .add(
                "bash",
                "*",
                Effect::Allow,
                RuleScope::Agent(persona.into()),
                RuleOrigin::Always,
            )
            .unwrap();
        rules
            .add(
                "write",
                "a",
                Effect::Allow,
                withnav_harness::permission::rules::agent_in_workspace(
                    persona,
                    &host.folder(persona),
                )
                .unwrap(),
                RuleOrigin::Always,
            )
            .unwrap();
    }
    let open = host.task("Ouverte", "notes").await;
    let done = host.task("Finie", "notes").await;
    host.engine.finish_task_as_owner(&done, 0).await.unwrap();

    let path = "/api/v1/personas/notes/deletion";
    let (status, shown) = host.read(path).await;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(
        shown,
        json!({"persona": "notes", "builtin": false, "conversations": 1, "facts": 2,
            "folder": {"path": host.folder("notes"), "files": 2, "bytes": 8, "links": 1},
            "kept": [], "open_tasks": 1, "blockers": []})
    );
    let folder = shown["folder"]["path"].clone();
    for (body, status, code) in [
        (
            json!({"confirm": "Notes", "folder": folder}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "confirmation_mismatch",
        ),
        (
            json!({"confirm": "notes", "folder": null}),
            StatusCode::CONFLICT,
            "deletion_changed",
        ),
        (
            json!({"confirm": "notes", "folder": host.folder("budget")}),
            StatusCode::CONFLICT,
            "deletion_changed",
        ),
        (
            json!({"confirm": "notes"}),
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
    ] {
        let refused = host.post(path, body).await;
        assert_eq!(
            (refused.0, refused.1["code"].as_str()),
            (status, Some(code))
        );
    }
    assert!(!host.marker("notes").exists());
    assert!(host.entry("notes").await.is_some());

    let (status, deleted) = host
        .post(path, json!({"confirm": "notes", "folder": folder}))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{deleted}");
    assert_eq!(
        deleted,
        json!({"persona": "notes", "state": "pending_restart", "tasks": 1, "grants": 0})
    );
    assert!(host.entry("notes").await.is_none());
    for path in [
        "/api/v1/personas/notes/conversations",
        "/api/v1/personas/notes/definition",
        "/api/v1/personas/notes/memory",
        path,
    ] {
        assert_eq!(host.read(path).await.0, StatusCode::NOT_FOUND, "{path}");
    }
    let refused = host
        .post(
            "/api/v1/tasks",
            json!({"title": "x", "category": "c", "assignee": "persona:notes"}),
        )
        .await;
    assert_eq!(refused.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        host.history("notes").is_file(),
        "a database still open is not erased"
    );
    assert!(host.folder("notes").join("a.txt").is_file());
    assert_eq!(
        host.change("notes").await.unwrap()["state"],
        "pending_restart"
    );
    let mut again = edit_of(&host.read("/api/v1/personas/budget/definition").await.1);
    again["revision"] = json!("new");
    let refused = host
        .owner("PUT", "/api/v1/personas/notes/definition", again.clone())
        .await;
    assert_eq!(refused.0, StatusCode::UNPROCESSABLE_ENTITY, "{}", refused.1);

    let host = host.restart().await;
    assert_eq!(host.report.len(), 1, "{:?}", host.report);
    assert!(host.report[0].contains("notes"));
    for gone in [
        host.history("notes"),
        host.dirs.data_dir.join("personas/notes.db-wal"),
        host.dirs.data_dir.join("personas/notes.db-shm"),
        host.dirs.data_dir.join("personas/notes.db.instances"),
        host.folder("notes"),
        host.dirs.personas_dir.join("notes"),
        host.definition("notes"),
        host.marker("notes"),
    ] {
        assert!(
            std::fs::symlink_metadata(&gone).is_err(),
            "{}",
            gone.display()
        );
    }
    assert_eq!(
        std::fs::read_to_string(outside.join("precious.txt")).unwrap(),
        "precious"
    );
    assert_eq!((host.facts("notes"), host.facts("budget")), (0, 2));
    assert!(
        rusqlite::Connection::open(host.dirs.data_dir.join("withnav.db"))
            .unwrap()
            .execute("DELETE FROM memory_versions", [])
            .is_err(),
        "the register refuses to drop a version again"
    );
    let left: Vec<_> = rules
        .list(&RuleFilter::default())
        .unwrap()
        .into_iter()
        .map(|rule| format!("{:?}", rule.scope))
        .collect();
    assert_eq!(left.len(), 2, "{left:?}");
    assert!(left.iter().all(|scope| scope.contains("budget")));
    assert!(host.folder("budget").join("sub/b.txt").is_file());
    let (_, list) = host.read("/api/v1/personas/budget/conversations").await;
    assert_eq!(list["sessions"].as_array().unwrap().len(), 1);
    let item = |id: &str| host.engine.task(id).unwrap().unwrap().item;
    assert_eq!(item(&open).assignee.kind, "owner");
    assert_eq!(item(&done).assignee.id.as_deref(), Some("notes"));

    let (status, _) = host
        .owner("PUT", "/api/v1/personas/notes/definition", again)
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let host = host.restart().await;
    assert_eq!(host.entry("notes").await.unwrap(), json!({"id": "notes"}));
    let (_, list) = host.read("/api/v1/personas/notes/conversations").await;
    assert_eq!(list["sessions"], json!([]));
    host.personas.close().await;
}

// Given the Coordinator, and personas each held by one thing: a turn, a mission, a Telegram
//   topic, an unreadable Telegram file
// When the owner would delete each
// Then each is refused naming its cause, no marker is written and the persona is still served
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persona_in_use_is_not_deleted() {
    let host = Host::with(slow_model().await, &[("notes.md", NOTES)]).await;
    for (method, body) in [
        ("GET", Value::Null),
        ("POST", json!({"confirm": "coordinator", "folder": null})),
    ] {
        let refused = host
            .owner(method, "/api/v1/personas/coordinator/deletion", body)
            .await;
        assert_eq!(
            (refused.0, refused.1["code"].as_str()),
            (StatusCode::CONFLICT, Some("persona_protected"))
        );
    }
    let refused = async |persona: &str, code: &str| {
        let (status, body) = host.delete(persona).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::CONFLICT, Some("persona_in_use")),
            "{body}"
        );
        assert_eq!(body["errors"][0]["code"], code, "{body}");
        assert!(!host.marker(persona).exists());
        assert!(host.entry(persona).await.is_some());
    };
    let id = host.converse("notes").await;
    host.say("notes", &id, "Bonjour").await;
    refused("notes", "turn_running").await;
    let (status, mission) = host
        .post(
            "/api/v1/missions",
            json!({"persona": "ops", "goal": "Lire le rapport", "in_minutes": 60}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{mission}");
    refused("ops", "mission").await;
    let telegram = host.dirs.config_dir.join("telegram.json");
    let topics =
        json!({"owner_user_id": 7, "forum": {"chat_id": -1001, "topics": {"12": "budget"}}});
    std::fs::write(&telegram, topics.to_string()).unwrap();
    refused("budget", "telegram_topic").await;
    std::fs::write(&telegram, "{").unwrap();
    refused("shopper", "telegram_unreadable").await;
    host.personas.close().await;
}

// Given a persona whose working folder the owner chose elsewhere, after it had worked in its own
// When the owner deletes it
// Then the chosen folder is shown as left in place and is, whole, after the restart; its own old
//   folder is erased
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_the_owner_chose_is_never_erased() {
    let elsewhere =
        "---\ndescription: Works in a project\nroot: {root}/project\n---\nYou work in a project.\n";
    let host = Host::with(
        support::scripted_model().await,
        &[("builder.md", elsewhere)],
    )
    .await;
    let project = host._root.path().join("project");
    write(&project.join("src/main.rs"), "fn main() {}");
    write(&host.folder("builder").join("old.txt"), "old");
    let (_, shown) = host.read("/api/v1/personas/builder/deletion").await;
    assert_eq!(shown["kept"][0]["path"], json!(project), "{shown}");
    assert_eq!(shown["kept"][0]["code"], "elsewhere");
    assert_eq!(shown["folder"]["path"], json!(host.folder("builder")));
    assert_eq!(host.delete("builder").await.0, StatusCode::ACCEPTED);
    let host = host.restart().await;
    assert!(host.entry("builder").await.is_none());
    assert!(!host.folder("builder").exists());
    assert_eq!(
        std::fs::read_to_string(project.join("src/main.rs")).unwrap(),
        "fn main() {}"
    );
    host.personas.close().await;
}

// Given a confirmed deletion whose folder another folder came to replace before the restart: its
//   place now holds a link to the owner's project
// When the host starts
// Then the link's target is untouched and the start says the folder was left in place
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_swapped_for_a_link_before_the_restart_is_left() {
    let host = Host::new().await;
    write(&host.folder("notes").join("a.txt"), "a");
    let project = host._root.path().join("project");
    write(&project.join("precious.txt"), "precious");
    assert_eq!(host.delete("notes").await.0, StatusCode::ACCEPTED);
    let folder = host.folder("notes");
    std::fs::rename(&folder, host._root.path().join("aside")).unwrap();
    std::os::unix::fs::symlink(&project, &folder).unwrap();
    let host = host.restart().await;
    assert_eq!(
        std::fs::read_to_string(project.join("precious.txt")).unwrap(),
        "precious"
    );
    assert!(
        host.report[0].contains("left in place"),
        "{:?}",
        host.report
    );
    assert!(host.entry("notes").await.is_none());
    host.personas.close().await;
}

// Given Shopper, a built-in persona the owner edited
// When the owner deletes it, restarts twice, restores it and restarts
// Then it does not come back by itself; its restore is refused while its data waits to be erased,
//   offered after, and brings back the built-in definition; nothing else can be restored
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_built_in_persona_comes_back_only_when_restored() {
    let host = Host::new().await;
    let path = "/api/v1/personas/shopper/definition";
    let mut edit = edit_of(&host.read(path).await.1);
    edit["role"] = json!("Edited by the owner.");
    assert_eq!(host.owner("PUT", path, edit).await.0, StatusCode::OK);
    assert_eq!(host.delete("shopper").await.0, StatusCode::ACCEPTED);
    let restore = "/api/v1/personas/shopper/restore";
    let refused = host.post(restore, Value::Null).await;
    assert_eq!(
        (refused.0, refused.1["code"].as_str()),
        (StatusCode::CONFLICT, Some("deletion_pending"))
    );
    let host = host.restart().await.restart().await;
    assert!(host.report.is_empty(), "{:?}", host.report);
    assert!(host.entry("shopper").await.is_none());
    assert!(!host.definition("shopper").exists());
    assert_eq!(
        host.change("shopper").await.unwrap(),
        json!({"persona": "shopper", "builtin": true, "state": "deleted"})
    );
    for id in ["budget", "coordinator", "notes", "..%2Fnotes"] {
        let (status, _) = host
            .post(&format!("/api/v1/personas/{id}/restore"), Value::Null)
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{id}");
    }
    let restored = host.post(restore, Value::Null).await;
    assert_eq!(
        restored,
        (
            StatusCode::OK,
            json!({"persona": "shopper", "pending_restart": ["persona"]})
        )
    );
    assert_eq!(host.change("shopper").await.unwrap()["state"], "created");
    let host = host.restart().await;
    assert!(host.entry("shopper").await.is_some());
    let builtin = BUILTIN
        .iter()
        .find(|(persona, _)| *persona == Persona::Shopper)
        .unwrap()
        .1;
    assert_eq!(
        std::fs::read_to_string(host.definition("shopper")).unwrap(),
        builtin
    );
    host.personas.close().await;
}

// Given a host that stopped right after writing the marker (nothing let go yet), then one that
//   stopped half-way through erasing
// When the next host starts
// Then each deletion is completed, the persona never served in between
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_deletion_is_completed_at_the_next_start() {
    let host = Host::new().await;
    write(&host.folder("notes").join("a.txt"), "a");
    let open = host.task("Ouverte", "notes").await;
    let folder = host.folder("notes");
    let (root, dirs, provider, cookie) = host.stop().await;
    let marker = dirs.personas_dir.join("notes.deleted");
    std::fs::write(
        &marker,
        json!({"stage": "requested", "folder": folder, "root": null}).to_string(),
    )
    .unwrap();
    let host = Host::start(root, dirs, provider, cookie).await;
    assert!(host.entry("notes").await.is_none());
    assert_eq!(
        host.engine.task(&open).unwrap().unwrap().item.assignee.kind,
        "owner"
    );
    assert!(!folder.exists() && !host.definition("notes").exists() && !marker.exists());

    // Budget's database is gone and its files and definition are not.
    write(&host.folder("budget").join("a.txt"), "a");
    let (root, dirs, provider, cookie) = host.stop().await;
    std::fs::remove_file(dirs.data_dir.join("personas/budget.db")).unwrap();
    let marker = dirs.personas_dir.join("budget.deleted");
    let folder = dirs.persona_roots.join("budget");
    std::fs::write(
        &marker,
        json!({"stage": "erasing", "folder": folder, "root": null}).to_string(),
    )
    .unwrap();
    let host = Host::start(root, dirs, provider, cookie).await;
    assert!(host.entry("budget").await.is_none());
    assert!(!folder.exists() && !host.definition("budget").exists());
    assert_eq!(host.change("budget").await.unwrap()["state"], "deleted");
    host.personas.close().await;
}

// Given a marker written before the engine let go, and a mission scheduled for the persona since
// When the next host starts
// Then nothing is erased, the deletion is withdrawn with its cause, and the persona is whole
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_deletion_something_depends_on_is_withdrawn() {
    let host = Host::new().await;
    write(&host.folder("notes").join("a.txt"), "a");
    host.post(
        "/api/v1/missions",
        json!({"persona": "notes", "goal": "Relire", "in_minutes": 60}),
    )
    .await;
    let (root, dirs, provider, cookie) = host.stop().await;
    let folder = dirs.persona_roots.join("notes");
    std::fs::write(
        dirs.personas_dir.join("notes.deleted"),
        json!({"stage": "requested", "folder": folder, "root": null}).to_string(),
    )
    .unwrap();
    let host = Host::start(root, dirs, provider, cookie).await;
    assert!(
        host.report[0].contains("withdrawn") && host.report[0].contains("mission"),
        "{:?}",
        host.report
    );
    assert_eq!(host.entry("notes").await.unwrap(), json!({"id": "notes"}));
    assert!(folder.join("a.txt").is_file());
    host.personas.close().await;
}

// Given a confirmed deletion with a folder that cannot be emptied
// When the host starts, then starts again once it can be
// Then the first start serves everyone else and tells the owner why it is not finished; the
//   second finishes it
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deletion_that_fails_is_told_and_tried_again() {
    use std::os::unix::fs::PermissionsExt;
    let host = Host::new().await;
    let locked = host.folder("notes").join("locked");
    write(&locked.join("a.txt"), "a");
    assert_eq!(host.delete("notes").await.0, StatusCode::ACCEPTED);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
    let host = host.restart().await;
    let change = host.change("notes").await.unwrap();
    assert_eq!(change["state"], "failed", "{change}");
    assert!(change["error"].as_str().unwrap().contains("notes"));
    assert!(host.entry("notes").await.is_none());
    assert!(host.entry("budget").await.is_some());
    assert!(
        host.definition("notes").is_file(),
        "the definition goes last"
    );
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
    let host = host.restart().await;
    assert!(host.change("notes").await.is_none());
    assert!(!host.folder("notes").exists() && !host.definition("notes").exists());
    host.personas.close().await;
}
