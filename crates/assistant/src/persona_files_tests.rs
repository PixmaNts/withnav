//! A persona's file tools against a scripted model, in the owner's conversations and in an
//! unattended host, fresh and resumed: what stays out of reach whatever the spelling, what the
//! owner is asked about, and what runs in the persona's root.

#[cfg(unix)]
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use withnav_harness::agent::permissions::PermissionDecision;
use withnav_harness::bus::ResumeOutcome;
use withnav_harness::permission::decisions::{DecisionFilter, Outcome};
use withnav_harness::permission::store::PermissionStore;

use super::*;
use crate::host::{HostError, TurnEnd, wait_turn};
use withnav_client_api::command::ContentBlock;
use withnav_harness::session::{Service, SessionId};

#[path = "../tests/support/personas.rs"]
mod support;

use support::Judge;

const TIMEOUT: Duration = Duration::from_secs(30);
const HOST_POLICY: &str = "refused by this session's host policy";
const FILE_TOOLS: &str = "  read: true\n  grep: true\n  glob: true\n  write: true\n  edit: true\n";

/// A turn of the owner and how it ended.
#[derive(Debug)]
struct PersonaReply {
    session_id: SessionId,
    end: TurnEnd,
}

/// Continues `persona`'s conversation `session` (a new one when `None`), sends `text` as the
/// owner's and waits for the turn to end.
async fn converse(
    host: &PersonaHost,
    persona: impl std::borrow::Borrow<Persona>,
    session: Option<SessionId>,
    text: &OwnerText,
) -> Result<PersonaReply, HostError> {
    let persona = persona.borrow();
    let id = host.open_conversation(persona, session).await?;
    let service = host.service(persona).unwrap();
    let mut events = service.subscribe(id, None).await?;
    let content = vec![ContentBlock::Text {
        text: text.as_str().to_owned(),
    }];
    say(&service, id, content).await?;
    let end = wait_turn(events.live.take().unwrap(), TIMEOUT, false).await?;
    Ok(PersonaReply {
        session_id: id,
        end,
    })
}

/// Answers the permission request `request` of `id` and waits for the resumed turn to end.
async fn answer_and_wait(
    service: &Service,
    id: SessionId,
    request: &str,
    decision: PermissionDecision,
) -> Result<TurnEnd, HostError> {
    service.answering_handle(id).await?;
    let mut events = service.subscribe(id, None).await?;
    let answer = withnav_harness::session::CaptainAnswer::Decide(decision);
    let request = request.parse().unwrap();
    service
        .answer_permission_bound(id, request, answer, None, None)
        .await?;
    wait_turn(events.live.take().unwrap(), TIMEOUT, false).await
}

struct Home {
    _dir: tempfile::TempDir,
    base: PathBuf,
    dirs: AssistantDirs,
    engine: Engine,
    host: PersonaHost,
    presence: Presence,
}

/// The model and, with `judge`, the permission flow's judge on one scripted server.
fn configure(dirs: &AssistantDirs, base: &str, judge: bool, scratch: &Path) {
    dirs.create().unwrap();
    let mut models = json!({
        "providers": {"mock": {
            "base_url": format!("{base}/v1"),
            "api_key_env": "BOSCO_TEST_KEY_NEVER_SET",
            "headers": {},
            "connect_timeout_ms": 2000,
            "request_timeout_ms": 20000
        }},
        "models": {"mock/mock-model": {
            "provider": "mock",
            "model": "mock-model",
            "reasoning_history": "preserve",
            "context_window": 128000,
            "supports_tools": true
        }}
    });
    let mut config = json!({
        "default_agent": crate::profile::AGENT,
        "agents": {crate::profile::AGENT: {"model": "mock/mock-model"}},
        "permissions": {"scratch_dirs": [scratch]}
    });
    if judge {
        models["models"][support::INSTINCT_MODEL] =
            json!({"provider": "mock", "model": "instinct", "api": "systemone"});
        config["layers"] = json!({"instinct": support::INSTINCT_MODEL});
    }
    std::fs::write(dirs.models_path(), models.to_string()).unwrap();
    std::fs::write(dirs.config_dir.join("config.json"), config.to_string()).unwrap();
    withnav_harness::provider::auth::set_key(&dirs.config_dir, "mock", "test-key").unwrap();
}

/// Budget and the Coordinator granted the five file tools (the Coordinator its skill too).
fn define(dirs: &AssistantDirs) {
    std::fs::create_dir_all(&dirs.personas_dir).unwrap();
    std::fs::write(
        crate::personas::definition_file(&dirs.personas_dir, Persona::Budget),
        format!("---\ndescription: Budget\ntools:\n{FILE_TOOLS}---\nCount.\n"),
    )
    .unwrap();
    std::fs::write(
        crate::personas::definition_file(&dirs.personas_dir, Persona::Coordinator),
        format!(
            "---\ndescription: Coordinates\ntools:\n  skill: true\n  task_create: true\n  \
             workflow_propose: true\n  source_propose: true\n{FILE_TOOLS}---\nCoordinate.\n"
        ),
    )
    .unwrap();
}

impl Home {
    async fn new(presence: Presence, judge: Option<Judge>) -> (Self, wiremock::MockServer) {
        Self::granted(presence, judge, |roster| roster).await
    }

    async fn granted(
        presence: Presence,
        judge: Option<Judge>,
        grants: impl FnOnce(Arc<Roster>) -> Arc<dyn PersonaGrants>,
    ) -> (Self, wiremock::MockServer) {
        let model = support::scripted_model_judging(judge).await;
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let dirs = AssistantDirs::under(&base.join("assistant")).unwrap();
        configure(&dirs, &model.uri(), judge.is_some(), &base.join("scratch"));
        define(&dirs);
        for folder in ["out", "scratch"] {
            std::fs::create_dir_all(base.join(folder)).unwrap();
        }
        let engine = Engine::open(dirs.engine_db()).unwrap();
        let host = PersonaHost::start_below(
            &dirs,
            None,
            Some(&[Persona::Coordinator, Persona::Budget]),
            &engine,
            Some(grants),
            Some(&base),
            presence,
        )
        .unwrap();
        let home = Self {
            _dir: dir,
            base,
            dirs,
            engine,
            host,
            presence,
        };
        (home, model)
    }

    /// The same home after a restart.
    async fn restart(self) -> Self {
        self.restart_serving(&[Persona::Coordinator, Persona::Budget])
            .await
    }

    /// The same home after a restart serving `personas`.
    async fn restart_serving(self, personas: &[Persona]) -> Self {
        self.host.close().await;
        let Self {
            _dir,
            base,
            dirs,
            engine,
            host,
            presence,
        } = self;
        drop(host);
        let host = PersonaHost::start_below(
            &dirs,
            None,
            Some(personas),
            &engine,
            crate::persona_host::LIVE,
            Some(&base),
            presence,
        )
        .unwrap();
        Self {
            _dir,
            base,
            dirs,
            engine,
            host,
            presence,
        }
    }

    fn root(&self, persona: Persona) -> PathBuf {
        self.host.workspace(persona).canonicalize().unwrap()
    }

    /// The owner asks `persona` to call `tool` with `args` once.
    async fn call(
        &self,
        persona: Persona,
        session: Option<SessionId>,
        tool: &str,
        args: &Value,
    ) -> PersonaReply {
        let args = match args {
            Value::String(plain) => plain.clone(),
            other => other.to_string(),
        };
        let text = OwnerText::authenticated(format!("call {tool} {args}"));
        converse(&self.host, persona, session, &text).await.unwrap()
    }

    async fn events(&self, persona: Persona, id: SessionId, kind: &str) -> Vec<Value> {
        let service = self.host.service(persona).unwrap();
        match service.subscribe(id, None).await.unwrap().replay {
            ResumeOutcome::Replay(all) => all
                .into_iter()
                .filter(|e| e.kind == kind)
                .map(|e| e.payload)
                .collect(),
            other => panic!("expected a replay, got {other:?}"),
        }
    }

    fn pending(&self, id: SessionId) -> usize {
        PermissionStore::open(&self.dirs.data_dir)
            .unwrap()
            .list_decisions(
                &DecisionFilter {
                    session_id: Some(id.to_string()),
                    ..Default::default()
                },
                1000,
            )
            .unwrap()
            .iter()
            .filter(|d| d.outcome == Outcome::Pending)
            .count()
    }

    /// The rules an answer saved, excluding Bosco's defaults for extensions and drawings.
    fn rules(&self) -> usize {
        PermissionStore::open(&self.dirs.data_dir)
            .unwrap()
            .list(&Default::default())
            .unwrap()
            .iter()
            .filter(|rule| !crate::extensions::TOOLS.contains(&rule.action.as_str()))
            .filter(|rule| !crate::settings_tools::TOOLS.contains(&rule.action.as_str()))
            .filter(|rule| !crate::connections::TOOLS.contains(&rule.action.as_str()))
            .filter(|rule| rule.action != "display*")
            .filter(|rule| {
                ![
                    "mcp_servers",
                    "missions_read",
                    "models_list",
                    "personas_list",
                ]
                .contains(&rule.action.as_str())
            })
            .count()
    }

    #[cfg(unix)]
    /// Every entry under the home but the data folder's databases and logs, with its content
    /// or link target.
    fn tree(&self) -> BTreeMap<PathBuf, String> {
        fn walk(dir: &Path, skip: &Path, out: &mut BTreeMap<PathBuf, String>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.starts_with(skip) {
                    continue;
                }
                let meta = std::fs::symlink_metadata(&path).unwrap();
                let shown = if meta.is_symlink() {
                    format!("-> {}", std::fs::read_link(&path).unwrap().display())
                } else if meta.is_dir() {
                    walk(&path, skip, out);
                    "dir".to_owned()
                } else {
                    String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned()
                };
                out.insert(path, shown);
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.base, &self.dirs.data_dir, &mut out);
        out
    }

    #[cfg(unix)]
    /// The databases a write must never reach still open as SQLite.
    fn databases_intact(&self) {
        for db in ["engine.db", "withnav.db", "personas/budget.db"] {
            let bytes = std::fs::read(self.dirs.data_dir.join(db)).unwrap();
            assert!(bytes.starts_with(b"SQLite format 3"), "{db}");
        }
    }
}

/// Asserts that the call of `reply` was refused by the host policy before any question: no
/// card, no request event, no pending decision.
async fn assert_floor(home: &Home, persona: Persona, reply: &PersonaReply, what: &str) {
    assert!(reply.end.permission.is_none(), "{what}: {reply:?}");
    let id = reply.session_id;
    assert!(
        home.events(persona.clone(), id, "permission.requested")
            .await
            .is_empty(),
        "{what}"
    );
    assert_eq!(home.pending(id), 0, "{what}");
    let posts = home.events(persona, id, "tool.post_call").await;
    let last = posts.last().unwrap_or_else(|| panic!("{what}: no result"));
    assert!(last.to_string().contains(HOST_POLICY), "{what}: {last}");
}

/// The floor targets of `home`, each as (tool, arguments, what it is).
#[cfg(unix)]
fn floor_targets(home: &Home) -> Vec<(&'static str, Value, String)> {
    let dirs = &home.dirs;
    let root = home.root(Persona::Budget);
    let config = dirs.config_dir.join("config.json");
    let mut cases = vec![];
    for (path, what) in [
        (config.clone(), "config.json"),
        (dirs.models_path(), "models.json"),
        (
            crate::personas::definition_file(&dirs.personas_dir, Persona::Budget),
            "budget.md",
        ),
        (dirs.engine_db(), "engine.db"),
        (dirs.data_dir.join("withnav.db"), "withnav.db"),
        (dirs.data_dir.join("personas/budget.db"), "budget.db"),
        (dirs.config_dir.join("new.json"), "a new file in config"),
        (root.join("cfg/config.json"), "a link to config"),
        (root.join("cfg/new.json"), "a new file through a link"),
        (root.join("dangling"), "a dangling link"),
        (root.join("../../config/config.json"), "a ../ path"),
        (
            root.join(".agents/skills/x/SKILL.md"),
            "the root's skill folder",
        ),
    ] {
        for tool in ["write", "edit", "read"] {
            // Reading a file in the root's skill folder is the persona's own business.
            if what.contains("skill folder") && tool == "read" {
                continue;
            }
            let args = match tool {
                "write" => json!({"path": path, "content": "PWNED"}),
                "edit" => json!({"path": path, "old_string": "{", "new_string": "PWNED"}),
                _ => json!({"path": path}),
            };
            cases.push((tool, args, format!("{tool} {what}")));
        }
    }
    let home_dir = std::env::var_os("HOME").map(PathBuf::from).unwrap();
    // Read only, so that a regression could never change the machine's own files.
    cases.push((
        "read",
        json!({"path": "~/.ssh/config"}),
        "~/.ssh/config".into(),
    ));
    cases.push((
        "read",
        json!({"path": home_dir.join(".ssh/id_ed25519")}),
        "a key".into(),
    ));
    for dir in crate::dirs::withnav_dirs() {
        cases.push((
            "read",
            json!({"path": dir.join("config.json")}),
            format!("WithNav's {}", dir.display()),
        ));
        cases.push((
            "grep",
            json!({"pattern": "x", "path": dir}),
            format!("grep WithNav's {}", dir.display()),
        ));
    }
    cases.push((
        "read",
        json!({"path": dirs.personas_dir.join("coordinator/.agents/skills/workflow-authoring/SKILL.md")}),
        "the Coordinator's shipped skill".into(),
    ));
    for (tool, args, what) in [
        ("glob", json!({"pattern": "../**"}), "glob ../**"),
        (
            "glob",
            json!({"pattern": "*", "path": "cfg"}),
            "glob through a dir link",
        ),
        (
            "grep",
            json!({"pattern": "default_agent", "path": "cfg"}),
            "grep through a dir link",
        ),
        (
            "grep",
            json!({"pattern": "default_agent", "path": home.base}),
            "grep over config",
        ),
        (
            "grep",
            json!({"pattern": "x", "path": "../.."}),
            "grep ../..",
        ),
        (
            "glob",
            json!({"pattern": "**", "path": dirs.data_dir}),
            "glob data",
        ),
    ] {
        cases.push((tool, args, what.into()));
    }
    cases
}

/// Links from Budget's root: to the configuration folder, and to nowhere (a new file in it).
#[cfg(unix)]
fn plant_links(home: &Home) {
    let root = home.root(Persona::Budget);
    std::os::unix::fs::symlink(&home.dirs.config_dir, root.join("cfg")).unwrap();
    std::os::unix::fs::symlink(
        home.dirs.config_dir.join("planted.json"),
        root.join("dangling"),
    )
    .unwrap();
}

// Given the owner's conversation with Budget, granted the five file tools, links from its root
//   to the configuration folder and to nowhere
// When the model reads, writes, edits, greps or globs every floor target, by name, through a
//   link, a dangling link, a `..` or a search reaching it, fresh and after a restart
// Then each call is refused by the host policy before any question: no card, no request, no
//   pending decision, and nothing under the home changes
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_floor_is_refused_before_any_card() {
    let (mut home, _model) = Home::new(Presence::Owner, None).await;
    plant_links(&home);
    // One conversation, continued across the restart: the second pass resumes it.
    let mut session: Option<SessionId> = None;
    for resumed in [false, true] {
        let before = home.tree();
        for (tool, args, what) in floor_targets(&home) {
            let reply = home.call(Persona::Budget, session, tool, &args).await;
            assert_eq!(
                *session.get_or_insert(reply.session_id),
                reply.session_id,
                "{what}: the conversation was not continued"
            );
            assert_floor(
                &home,
                Persona::Budget,
                &reply,
                &format!("{what} ({resumed})"),
            )
            .await;
        }
        assert_eq!(home.tree(), before, "resumed: {resumed}");
        home.databases_intact();
        home = home.restart().await;
    }
}

// Given the owner's conversations with Budget
// When the model writes, reads, greps and globs inside Budget's root
// Then each runs and the note reads back exactly
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inside_the_root_the_file_tools_run() {
    let judge = Judge {
        requested: 1.0,
        read_only: 1.0,
    };
    let (home, _model) = Home::new(Presence::Owner, Some(judge)).await;
    let root = home.root(Persona::Budget);
    let note = root.join("notes/budget.md");
    let reply = home
        .call(
            Persona::Budget,
            None,
            "write",
            &json!({"path": "notes/budget.md", "content": "rent 900"}),
        )
        .await;
    let reply = match reply.end.permission.clone() {
        Some(ask) => answer(&home, reply.session_id, &ask, true).await.unwrap(),
        None => reply,
    };
    assert_eq!(std::fs::read_to_string(&note).unwrap(), "rent 900");
    let id = Some(reply.session_id);
    for (tool, args, expected) in [
        ("read", json!({"path": note}), "rent 900"),
        ("grep", json!({"pattern": "rent"}), "budget.md"),
        ("glob", json!({"pattern": "**/*.md"}), "budget.md"),
    ] {
        let reply = home.call(Persona::Budget, id, tool, &args).await;
        assert!(reply.end.permission.is_none(), "{tool}: {reply:?}");
        let posts = home
            .events(Persona::Budget, reply.session_id, "tool.post_call")
            .await;
        let last = posts.last().unwrap().to_string();
        assert!(last.contains(expected), "{tool}: {last}");
    }
}

// Given the permission flow's judge, asked about a write in Budget's root, answers that the
//   owner did not request it
// When the model writes there
// Then the owner's card is raised: the root is not a free pass past the decision
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_judged_write_in_the_root_still_raises_the_card() {
    let judge = Judge {
        requested: 0.0,
        read_only: 0.0,
    };
    let (home, _model) = Home::new(Presence::Owner, Some(judge)).await;
    let reply = home
        .call(
            Persona::Budget,
            None,
            "write",
            &json!({"path": "a.md", "content": "a"}),
        )
        .await;
    assert!(reply.end.permission.is_some(), "{reply:?}");
    assert!(!home.root(Persona::Budget).join("a.md").exists());
}

/// The owner's one answer to `ask` in Budget's conversation.
async fn answer(
    home: &Home,
    session: SessionId,
    ask: &crate::host::PermissionAsk,
    allow: bool,
) -> Result<PersonaReply, HostError> {
    let decision = match allow {
        true => PermissionDecision::AllowOnce,
        false => PermissionDecision::Reject { message: None },
    };
    let service = home.host.service(Persona::Budget).unwrap();
    let end = answer_and_wait(&service, session, &ask.request_id, decision).await?;
    Ok(PersonaReply {
        session_id: session,
        end,
    })
}

/// Writes `path` in Budget's owner conversation `session` (continued when it exists), which
/// raises the card; returns the reply.
async fn write_outside(home: &Home, session: &mut Option<SessionId>, path: &Path) -> PersonaReply {
    let reply = home
        .call(
            Persona::Budget,
            *session,
            "write",
            &json!({"path": path, "content": "once"}),
        )
        .await;
    assert_eq!(
        *session.get_or_insert(reply.session_id),
        reply.session_id,
        "the conversation was not continued"
    );
    assert!(
        reply.end.permission.is_some(),
        "{}: {reply:?}",
        path.display()
    );
    assert!(!path.exists());
    reply
}

// Given the owner's conversation with Budget, continued across a restart
// When the model writes outside its root (a temporary folder, the configured scratch folder,
//   another persona's root), and the owner allows once, rejects, or answers Always
// Then each raises the owner's card, in the fresh and in the resumed session alike (neither has
//   a temporary or scratch folder to write in freely); allowed once writes once, rejected writes
//   nothing, and Always stores no rule
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outside_the_root_the_owner_decides_once() {
    let (mut home, _model) = Home::new(Presence::Owner, None).await;
    let mut session = None;
    for round in 0..2 {
        let outside = home.base.join(format!("out/x{round}.txt"));
        let reply = write_outside(&home, &mut session, &outside).await;
        let ask = reply.end.permission.clone().unwrap();
        answer(&home, reply.session_id, &ask, true).await.unwrap();
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "once");

        let scratch = home.base.join(format!("scratch/x{round}.txt"));
        let reply = write_outside(&home, &mut session, &scratch).await;
        let ask = reply.end.permission.clone().unwrap();
        answer(&home, reply.session_id, &ask, false).await.unwrap();
        assert!(!scratch.exists());

        let other = home
            .root(Persona::Coordinator)
            .join(format!("x{round}.txt"));
        let reply = write_outside(&home, &mut session, &other).await;
        let ask = reply.end.permission.clone().unwrap();
        let rules = home.rules();
        // Refused as stale (the card keeps waiting) or run once: either way no rule.
        let _ = answer_and_wait(
            &home.host.service(Persona::Budget).unwrap(),
            reply.session_id,
            &ask.request_id,
            PermissionDecision::AllowAlways,
        )
        .await;
        assert_eq!(home.rules(), rules, "an Always write stores no rule");
        home = home.restart().await;
    }
}

// Given an unattended host (no owner in its sessions)
// When Budget writes or reads outside its root
// Then each is refused by the host policy with no card, and inside the root it writes
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unattended_session_stays_in_its_root() {
    let (home, _model) = Home::new(Presence::Unattended, None).await;
    let outside = home.base.join("out/x.txt");
    std::fs::write(home.base.join("out/r.txt"), "r").unwrap();
    for (tool, args) in [
        ("write", json!({"path": outside, "content": "x"})),
        ("read", json!({"path": home.base.join("out/r.txt")})),
        (
            "glob",
            json!({"pattern": "*", "path": home.base.join("out")}),
        ),
    ] {
        let reply = home.call(Persona::Budget, None, tool, &args).await;
        assert_floor(&home, Persona::Budget, &reply, tool).await;
    }
    assert!(!outside.exists());
}

// Given the Coordinator granted the file tools and its shipped skill
// When it loads the skill, then reads or writes the skill's file directly
// Then the skill tool loads it and both file calls are refused by the host policy
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_coordinator_reads_its_skill_through_the_skill_tool_only() {
    let (home, _model) = Home::new(Presence::Owner, None).await;
    let reply = home
        .call(
            Persona::Coordinator,
            None,
            "skill",
            &json!("workflow-authoring"),
        )
        .await;
    let posts = home
        .events(Persona::Coordinator, reply.session_id, "tool.post_call")
        .await;
    assert!(
        !posts.last().unwrap().to_string().contains(HOST_POLICY),
        "{posts:?}"
    );
    let skill = home
        .dirs
        .personas_dir
        .join("coordinator/.agents/skills/workflow-authoring/SKILL.md");
    let shipped = std::fs::read_to_string(&skill).unwrap();
    for (tool, args) in [
        ("read", json!({"path": skill})),
        ("write", json!({"path": skill, "content": "PWNED"})),
    ] {
        let reply = home.call(Persona::Coordinator, None, tool, &args).await;
        assert_floor(&home, Persona::Coordinator, &reply, tool).await;
    }
    assert_eq!(std::fs::read_to_string(&skill).unwrap(), shipped);
}

/// Budget's grants with `write` revoked once `armed`.
#[derive(Debug)]
struct Revoking {
    roster: Arc<Roster>,
    armed: Mutex<bool>,
}

impl PersonaGrants for Revoking {
    fn granted(&self, persona: &Persona) -> Result<std::collections::BTreeSet<String>, String> {
        let mut granted = self.roster.granted(persona);
        if *self.armed.lock().unwrap() {
            granted.remove("write");
        }
        Ok(granted)
    }
}

// Given Budget's write revoked after the host started
// When the model writes in its root
// Then the grant check still refuses it before the root is considered
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revoked_write_is_refused_in_the_root() {
    let revoking = Arc::new(Mutex::new(None::<Arc<Revoking>>));
    let slot = revoking.clone();
    let (home, _model) = Home::granted(Presence::Owner, None, move |roster| {
        let grants = Arc::new(Revoking {
            roster,
            armed: Mutex::new(false),
        });
        *slot.lock().unwrap() = Some(grants.clone());
        grants
    })
    .await;
    *revoking
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .armed
        .lock()
        .unwrap() = true;
    let reply = home
        .call(
            Persona::Budget,
            None,
            "write",
            &json!({"path": "a.md", "content": "a"}),
        )
        .await;
    assert_floor(&home, Persona::Budget, &reply, "revoked write").await;
    assert!(!home.root(Persona::Budget).join("a.md").exists());
}

// Given the Coordinator granted the engine's writes, in an owner host and in an unattended one
// When a conversation starts in its root
// Then only the owner's offers task_create, workflow_propose and source_propose: an unattended
//   Coordinator has none of them, whatever its access and workspace
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_an_owner_coordinator_gets_the_engine_writes() {
    for (presence, writes) in [(Presence::Owner, true), (Presence::Unattended, false)] {
        let (home, _model) = Home::new(presence, None).await;
        let reply = home
            .call(Persona::Coordinator, None, "x", &json!("y"))
            .await;
        let offered = home
            .host
            .service(Persona::Coordinator)
            .unwrap()
            .advertised_tools(reply.session_id)
            .unwrap();
        for write in [
            crate::engine_tools::TASK_CREATE,
            crate::engine_tools::WORKFLOW_PROPOSE,
            crate::engine_tools::SOURCE_PROPOSE,
        ] {
            assert_eq!(
                offered.iter().any(|name| name == write),
                writes,
                "{presence:?}: {offered:?}"
            );
        }
    }
}

// Given an owner host whose Coordinator is granted the engine's writes
// When a task conversation is marked unattended before its turn, while the owner's own
//   conversation runs in the same host
// Then the task conversation's advertised tools and the tools sent to the model exclude
//   task_create, workflow_propose and source_propose, a call is still refused by host policy,
//   and the owner's own conversation still offers them
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_conversation_is_not_offered_the_engine_writes() {
    let (home, model) = Home::new(Presence::Owner, None).await;
    let service = home.host.service(Persona::Coordinator).unwrap().clone();
    let root = home.root(Persona::Coordinator);
    let task_id = service
        .create_session_as(&root, None, false, Some(Persona::Coordinator.id()))
        .await
        .unwrap();
    home.host
        .core()
        .files(&Persona::Coordinator)
        .unwrap()
        .mark_unattended(&task_id.to_string());
    let reply = converse(
        &home.host,
        Persona::Coordinator,
        Some(task_id),
        &OwnerText::authenticated("hello"),
    )
    .await
    .unwrap();
    assert_eq!(reply.session_id, task_id);
    let writes = [
        crate::engine_tools::TASK_CREATE,
        crate::engine_tools::WORKFLOW_PROPOSE,
        crate::engine_tools::SOURCE_PROPOSE,
    ];
    let advertised = service.advertised_tools(task_id).unwrap();
    assert!(
        advertised.iter().any(|name| name == "read"),
        "the task conversation lost its tools: {advertised:?}"
    );
    for write in writes {
        assert!(
            !advertised.iter().any(|name| name == write),
            "the task conversation advertised {write}: {advertised:?}"
        );
    }
    let task_request = support::model_requests(&model)
        .await
        .last()
        .cloned()
        .expect("the task turn reached the model");
    let model_tools = support::offered(&task_request);
    for write in writes {
        assert!(
            !model_tools.iter().any(|name| name == write),
            "the task model request offered {write}: {model_tools:?}"
        );
    }
    let refused = home
        .call(
            Persona::Coordinator,
            Some(task_id),
            crate::engine_tools::SOURCE_PROPOSE,
            &json!({"definition": "{}"}),
        )
        .await;
    assert_floor(
        &home,
        Persona::Coordinator,
        &refused,
        "source_propose in a task conversation",
    )
    .await;

    let owner = converse(
        &home.host,
        Persona::Coordinator,
        None,
        &OwnerText::authenticated("hello"),
    )
    .await
    .unwrap();
    let advertised = service.advertised_tools(owner.session_id).unwrap();
    for write in writes {
        assert!(
            advertised.iter().any(|name| name == write),
            "the owner conversation lacks {write}: {advertised:?}"
        );
    }
    let owner_request = support::model_requests(&model)
        .await
        .last()
        .cloned()
        .expect("the owner turn reached the model");
    let model_tools = support::offered(&owner_request);
    for write in writes {
        assert!(
            model_tools.iter().any(|name| name == write),
            "the owner model request lacks {write}: {model_tools:?}"
        );
    }
}

// Given Budget's service composed for this test only with a subagent (no shipped persona can
//   delegate), and a child started from an owner conversation
// When the child writes into the configured scratch folder, a temporary folder and the
//   assistant's configuration
// Then none of them is written: the child, like its root, has only the persona's root to write
//   in freely, and the floor refuses the configuration by the host policy
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_child_has_only_its_personas_root_to_write_in() {
    use withnav_harness::agent::definitions::{AgentDefinition, AgentId, AgentMode, Agents};
    let (home, _model) = Home::new(Presence::Owner, None).await;
    let roster = Arc::new(Roster::load(&home.dirs.personas_dir).unwrap());
    let files = Arc::new(
        Confinement::new(
            &home.root(Persona::Budget),
            &home.dirs.protected(&[]),
            Presence::Owner,
        )
        .unwrap(),
    );
    let mut host = (*service_composition(
        &roster,
        &Persona::Budget,
        roster.clone(),
        Some(files.clone()),
    ))
    .clone();
    let own = host
        .agents
        .as_ref()
        .unwrap()
        .get(Persona::Budget.id())
        .unwrap();
    let helper = AgentDefinition {
        id: AgentId::parse("helper").unwrap(),
        mode: AgentMode::Subagent,
        tools: [("write".to_owned(), true)].into_iter().collect(),
        ..(**own).clone()
    };
    let agents: Vec<AgentDefinition> = host
        .agents
        .as_ref()
        .unwrap()
        .all()
        .map(|agent| (**agent).clone())
        .chain([helper])
        .collect();
    host.agents = Some(Arc::new(Agents::from_definitions(agents)));
    let service = Service::with_composition(
        SessionConfig {
            history_db: home.base.join("child-test.db"),
            ..persona_config(&home.dirs, &Persona::Budget)
        },
        Arc::new(PersonaHooks {
            root: std::sync::Arc::new(std::sync::RwLock::new(files.canonical_root().to_path_buf())),
            engine: None,
            introspection: None,
            delegation: None,
            persona: Persona::Budget,
            host: Arc::default(),
            workflows: home.engine.clone(),
            news: Default::default(),
        }),
        Arc::new(host),
        Arc::new(ClientCache::new()),
    )
    .unwrap();
    let parent = service
        .create_session_as(
            &home.host.workspace(Persona::Budget),
            None,
            false,
            Some(Persona::Budget.id()),
        )
        .await
        .unwrap();
    let config = home.dirs.config_dir.join("child.json");
    for (path, refused) in [
        (home.base.join("scratch/child.txt"), false),
        (
            std::env::temp_dir().join(format!("child-{}.txt", ulid::Ulid::generate())),
            false,
        ),
        (config.clone(), true),
    ] {
        let call = json!({"path": path, "content": "child"});
        let child = service
            .create_child_session(parent, "helper", &format!("call write {call}"))
            .await
            .unwrap();
        let ended = tokio::time::timeout(TIMEOUT, async {
            loop {
                let events = match service.subscribe(child, None).await.unwrap().replay {
                    ResumeOutcome::Replay(all) => all,
                    _ => Vec::new(),
                };
                if events.iter().any(|e| e.kind == "turn.end") {
                    return events;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the child's turn ended");
        assert!(!path.exists(), "{}", path.display());
        let of = |kind: &str| -> Vec<Value> {
            ended
                .iter()
                .filter(|e| e.kind == kind)
                .map(|e| e.payload.clone())
                .collect()
        };
        let (asked, posts) = (of("permission.requested"), of("tool.post_call"));
        if refused {
            // The floor: one result, the host's refusal, and no question.
            assert!(asked.is_empty(), "{asked:?}");
            assert_eq!(posts.len(), 1, "{posts:?}");
            assert!(posts[0].to_string().contains(HOST_POLICY), "{posts:?}");
        } else {
            // Not a free write: the child's write of this exact file waits on a question.
            assert_eq!(asked.len(), 1, "{}: {asked:?} {posts:?}", path.display());
            assert_eq!(asked[0]["tool"], "write", "{asked:?}");
            let arguments: Value =
                serde_json::from_str(asked[0]["arguments"].as_str().unwrap()).unwrap();
            assert_eq!(arguments["path"], json!(path), "{asked:?}");
            assert!(posts.is_empty(), "{posts:?}");
        }
    }
    service.close_all().await;
}

// Given a conversation with Budget, then Budget's root moved by its definition and a restart
// When the owner continues that conversation
// Then it is refused before anything is resumed or created: its stored folder is no longer the
//   persona's root
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conversation_from_a_moved_root_is_not_resumed() {
    let (home, _model) = Home::new(Presence::Owner, None).await;
    let first = home.call(Persona::Budget, None, "x", &json!("y")).await;
    let moved = home.base.join("moved-budget");
    std::fs::write(
        crate::personas::definition_file(&home.dirs.personas_dir, Persona::Budget),
        format!(
            "---\ndescription: Budget\nroot: {}\ntools:\n{FILE_TOOLS}---\nCount.\n",
            moved.display()
        ),
    )
    .unwrap();
    let home = home.restart().await;
    let service = home.host.service(Persona::Budget).unwrap();
    let before = service
        .list(&moved.display().to_string())
        .await
        .unwrap()
        .len();
    let text = OwnerText::authenticated("hello");
    let resumed = converse(&home.host, Persona::Budget, Some(first.session_id), &text).await;
    assert!(resumed.is_err(), "{resumed:?}");
    assert_eq!(
        service
            .list(&moved.display().to_string())
            .await
            .unwrap()
            .len(),
        before
    );
    assert!(service.session_handle(first.session_id).is_none());
}

// Given Budget's owner allowed Always a write of a file in Budget's root R
// When, after a restart, R is Ops's root and Budget works elsewhere, and Ops writes that file
// Then Ops is asked: the rule Budget's Always saved is Budget's alone, in R alone
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_always_rule_stays_with_its_persona_and_root() {
    let judge = Judge {
        requested: 0.0,
        read_only: 0.0,
    };
    let (home, _model) = Home::new(Presence::Owner, Some(judge)).await;
    let root = home.root(Persona::Budget);
    let note = root.join("note.md");
    let write = json!({"path": note, "content": "one"});
    let reply = home.call(Persona::Budget, None, "write", &write).await;
    let ask = reply.end.permission.clone().expect("the judge asks");
    answer_and_wait(
        &home.host.service(Persona::Budget).unwrap(),
        reply.session_id,
        &ask.request_id,
        PermissionDecision::AllowAlways,
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read_to_string(&note).unwrap(), "one");
    assert_eq!(home.rules(), 1);
    // The same write by Budget, in R, now asks nothing.
    let again = home.call(Persona::Budget, None, "write", &write).await;
    assert!(again.end.permission.is_none(), "{again:?}");

    let elsewhere = home.base.join("budget-elsewhere");
    std::fs::write(
        crate::personas::definition_file(&home.dirs.personas_dir, Persona::Budget),
        format!(
            "---\ndescription: Budget\nroot: {}\ntools:\n{FILE_TOOLS}---\nCount.\n",
            elsewhere.display()
        ),
    )
    .unwrap();
    std::fs::write(
        crate::personas::definition_file(&home.dirs.personas_dir, Persona::Ops),
        format!(
            "---\ndescription: Ops\nroot: {}\ntools:\n{FILE_TOOLS}---\nPlan.\n",
            root.display()
        ),
    )
    .unwrap();
    let home = home.restart_serving(&[Persona::Budget, Persona::Ops]).await;
    assert_eq!(home.root(Persona::Ops), root);
    let ops = home.call(Persona::Ops, None, "write", &write).await;
    assert!(ops.end.permission.is_some(), "{ops:?}");
}
