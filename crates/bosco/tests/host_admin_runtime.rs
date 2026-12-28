//! The administration against the session runtime's own rules and against what runs on the models,
//! with the real host and real files: saves the runtime would refuse, models in use, secrets that
//! would follow an address, vanished models and replacements. Every directory is temporary; the
//! only provider contacted is a local fake.

use bosco::BoscoDirs;
use bosco::admin::{AdminError, HostAdmin};
use bosco_core::admin::{Assignments, Catalogue};
use bosco_core::api::web::Diagnostic;
use bosco_engine::ports::models::{CompleteRequest, DecideRequest, Decision, ModelFuture, Models};
use bosco_engine::{Engine, Proposal};
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const DECIDE: &str = "local/decide";
const OTHER: &str = "local/decide-other";

/// The decision models offered to a workflow; nothing is ever decided here.
struct Offered(Vec<&'static str>);

impl Models for Offered {
    fn supports(&self, model: &str) -> bool {
        self.0.contains(&model)
    }
    fn decide(&self, _: DecideRequest) -> ModelFuture<'_, Decision> {
        unreachable!("nothing runs")
    }
    fn complete(&self, _: CompleteRequest) -> ModelFuture<'_, Value> {
        unreachable!("nothing runs")
    }
}

struct Home {
    _root: tempfile::TempDir,
    dirs: BoscoDirs,
    admin: HostAdmin,
    engine: Engine,
}

/// A home serving its built-in personas, `budget` and `bosco` among them, with `models` and
/// `config` on disk.
fn home_with(models: Value, config: Value) -> Home {
    let root = tempfile::tempdir().unwrap();
    let dirs = BoscoDirs::under(root.path()).unwrap();
    dirs.create().unwrap();
    std::fs::write(dirs.models_path(), models.to_string()).unwrap();
    std::fs::write(dirs.config_dir.join("config.json"), config.to_string()).unwrap();
    let engine = Engine::open(dirs.engine_db()).unwrap();
    engine.set_personas(["bosco", "budget"]);
    engine.set_models(std::sync::Arc::new(Offered(vec![DECIDE, OTHER])));
    let admin = HostAdmin::new(engine.clone(), dirs.clone());
    Home {
        _root: root,
        dirs,
        admin,
        engine,
    }
}

fn home() -> Home {
    home_with(runtime_models(), runtime_config())
}

fn runtime_models() -> Value {
    json!({
        "providers": {"local": {"base_url": "http://127.0.0.1:9/v1", "api_key_env": "ADMIN_RUNTIME_KEY"}},
        "models": {
            "local/chat": {"provider": "local", "model": "chat", "api": "chat",
                           "supports_tools": true,
                           "variants": {"high": {"reasoning_effort": "high"}}},
            "local/decide": {"provider": "local", "model": "decide", "api": "systemone"},
            "local/decide-other": {"provider": "local", "model": "decide-other", "api": "systemone"}
        }
    })
}

fn runtime_config() -> Value {
    json!({
        "default_agent": "bosco",
        "agents": {"bosco": {"model": "local/chat"}},
        "layers": {"instinct": "local/decide"},
        "tui": {"theme": "dark"}
    })
}

impl Home {
    fn revision(&self) -> String {
        self.admin.state().unwrap().revision
    }

    fn files(&self) -> [Vec<u8>; 2] {
        [
            self.dirs.models_path(),
            self.dirs.config_dir.join("config.json"),
        ]
        .map(|file| std::fs::read(file).unwrap())
    }

    /// Writes the catalogue as the page would, `edit` applied to what it was shown.
    fn save_catalogue(
        &self,
        consent: bool,
        edit: impl FnOnce(&mut Value),
    ) -> Result<(), AdminError> {
        let state = self.admin.state().unwrap();
        let mut document = json!(state.catalogue);
        edit(&mut document);
        let catalogue: Catalogue = serde_json::from_value(document).unwrap();
        self.admin
            .write_catalogue(&state.revision, catalogue, consent)
            .map(drop)
    }

    fn save_assignments(&self, edit: impl FnOnce(&mut Value)) -> Result<(), AdminError> {
        let state = self.admin.state().unwrap();
        let mut document = json!(state.assignments);
        edit(&mut document);
        let assignments: Assignments = serde_json::from_value(document).unwrap();
        self.admin
            .write_assignments(&state.revision, assignments)
            .map(drop)
    }

    /// Gives `persona` a model of its own in its definition.
    fn persona_on(&self, persona: &str, model: &str) {
        let text = format!("---\ndescription: \"d\"\nmodel: \"{model}\"\n---\nWork.\n");
        std::fs::create_dir_all(&self.dirs.personas_dir).unwrap();
        std::fs::write(self.dirs.personas_dir.join(format!("{persona}.md")), text).unwrap();
    }

    /// An approved workflow of `budget` whose only decision runs on [`DECIDE`].
    async fn approve_workflow(&self, id: &str) {
        let definition = json!({
            "lang": 1, "kind": "workflow", "id": id, "persona": "budget", "mode": "parallel",
            "sensitivity": "private", "inputs": [], "subscribe": [{"event": "owner.note@1"}],
            "limits": {"allowance_s": 60}, "outputs": {"label": {"type": "string"}},
            "steps": [
                {"id": "triage", "model": DECIDE, "decide": {
                    "question": "Which category?",
                    "answers": {"first": [], "second": [], "unsure": []}}},
                {"id": "keep", "output": {"label": "triage.decision"}}
            ]
        });
        let bytes = serde_json::to_vec(&definition).unwrap();
        let proposal = self.engine.propose_workflow(bytes).await.unwrap();
        let Proposal::Proposed { proposal, .. } = proposal else {
            panic!("workflow refused: {proposal:?}");
        };
        let accepted = self.engine.accept_definition(&proposal, Vec::new()).await;
        accepted.unwrap().unwrap();
    }
}

fn refused(outcome: Result<(), AdminError>) -> Vec<Diagnostic> {
    match outcome {
        Err(AdminError::Refused(errors)) => errors,
        other => panic!("not refused: {other:?}"),
    }
}

fn unconfirmed(outcome: Result<(), AdminError>) -> Vec<String> {
    match outcome {
        Err(AdminError::Unconfirmed(errors)) => errors.into_iter().map(|e| e.path).collect(),
        other => panic!("no consent asked: {other:?}"),
    }
}

// Given a home whose personas run on the bosco role
// When a role is put on a decision model, on a variant its model does not offer, or the default
//   agent is moved to a role one persona's sessions do not know
// Then each save is refused with the runtime's reason, and the files keep their bytes
#[test]
fn an_assignment_the_session_runtime_would_refuse_is_never_saved() {
    let home = home();
    let before = home.files();
    let message = |outcome| {
        let errors = refused(outcome);
        assert_eq!(errors[0].code, "runtime_refused", "{errors:?}");
        errors[0].message.clone()
    };

    let variant = home.save_assignments(|d| d["agents"]["bosco"]["variant"] = json!("turbo"));
    assert!(message(variant).contains("invalid variant 'turbo'"));
    // `bosco` is now the default agent and the persona's own id: another role is what a persona's
    // sessions may not know.
    let default = home.save_assignments(|document| {
        document["agents"]["shopper"] = json!({"model": "local/chat"});
        document["default_agent"] = json!("shopper");
    });
    let message = message(default);
    assert!(message.contains("persona budget"), "{message}");
    assert!(!message.contains("persona shopper"), "{message}");
    assert_eq!(home.files()[1], before[1]);
}

// Given a home whose config.json cannot be edited (not a JSON object)
// When a catalogue is saved
// Then it fails and models.json is untouched
#[test]
fn a_config_file_that_cannot_be_edited_leaves_the_catalogue_file_intact() {
    let home = home();
    let state = home.admin.state().unwrap();
    let models_before = std::fs::read(home.dirs.models_path()).unwrap();
    std::fs::write(home.dirs.config_dir.join("config.json"), b"[1, 2]").unwrap();

    let outcome = home
        .admin
        .write_catalogue(&state.revision, state.catalogue, false);

    assert!(
        matches!(outcome, Err(AdminError::Unreadable(_))),
        "{outcome:?}"
    );
    assert_eq!(
        std::fs::read(home.dirs.models_path()).unwrap(),
        models_before
    );
}

// Given connections whose key comes from a set environment variable, or that hold a secret header
// When an edit alone would send it to another address, name another variable, or borrow it from a
//   new connection
// Then each is refused until confirmed, and a header's value is never shown
#[test]
fn a_usable_secret_never_follows_an_edit_alone() {
    let home = home();
    // `PATH` is set on every machine: it stands for a key's environment variable.
    home.save_catalogue(true, |d| {
        d["providers"]["local"]["api_key_env"] = json!("PATH");
    })
    .unwrap();
    let moved = home.save_catalogue(false, |d| {
        d["providers"]["local"]["base_url"] = json!("http://elsewhere/v1");
    });
    assert_eq!(unconfirmed(moved), ["/providers/local/base_url"]);
    let renamed = home.save_catalogue(false, |d| {
        d["providers"]["local"]["api_key_env"] = json!("HOME");
    });
    assert_eq!(unconfirmed(renamed), ["/providers/local/api_key_env"]);
    let borrowed = home.save_catalogue(false, |d| {
        d["providers"]["borrowed"] = json!({"base_url": "http://new/v1", "api_key_env": "PATH"});
    });
    assert_eq!(unconfirmed(borrowed), ["/providers/borrowed/base_url"]);

    home.save_catalogue(true, |d| {
        d["providers"]["local"] = json!({"base_url": "http://127.0.0.1:9/v1",
            "headers": {"X-Auth": "stored-secret"}});
    })
    .unwrap();
    let state = home.admin.state().unwrap();
    assert_eq!(state.catalogue.providers["local"].headers["X-Auth"], None);
    assert!(
        !serde_json::to_string(&state)
            .unwrap()
            .contains("stored-secret")
    );
    // The page sends the header back without a value: it moves with its value.
    let kept = home.save_catalogue(false, |d| {
        d["providers"]["local"]["base_url"] = json!("http://elsewhere/v1");
    });
    assert_eq!(unconfirmed(kept), ["/providers/local/base_url"]);
    let written = || -> Value {
        serde_json::from_slice(&std::fs::read(home.dirs.models_path()).unwrap()).unwrap()
    };
    assert_eq!(
        written()["providers"]["local"]["base_url"],
        "http://127.0.0.1:9/v1"
    );
    // Entered again, it is the owner's own choice.
    home.save_catalogue(false, |d| {
        d["providers"]["local"]["base_url"] = json!("http://elsewhere/v1");
        d["providers"]["local"]["headers"]["X-Auth"] = json!("new-secret");
    })
    .unwrap();
    assert_eq!(
        written()["providers"]["local"]["headers"]["X-Auth"],
        "new-secret"
    );
}

// Given a persona that runs on its own model, and an approved workflow that decides on one
// When a catalogue drops, disables or retypes either model
// Then each save is refused naming what still runs on it, and its usage names every consumer
#[tokio::test]
async fn a_model_a_persona_or_a_workflow_runs_on_cannot_be_removed() {
    let home = home();
    home.persona_on("budget", "local/chat");
    home.approve_workflow("tri").await;
    let usage = home.admin.usage("local/chat").unwrap();
    assert_eq!(
        (usage.roles, usage.personas),
        (vec!["agents.bosco".to_owned()], vec!["budget".to_owned()])
    );
    let usage = home.admin.usage(DECIDE).unwrap();
    assert_eq!(usage.roles, ["layers.instinct"]);
    assert_eq!(usage.workflows, ["tri"]);
    assert_eq!(
        home.admin.state().unwrap().used_by[DECIDE],
        ["layers.instinct", "workflow tri"]
    );

    let before = home.files();
    let index = |d: &Value, model: &str| {
        let models = d["models"].as_array().unwrap();
        models.iter().position(|m| m["model"] == model).unwrap()
    };
    let in_use = |outcome, named: &str| {
        let errors = refused(outcome);
        assert!(
            errors
                .iter()
                .any(|e| e.code == "model_in_use" && e.message.contains(named)),
            "{named}: {errors:?}"
        );
    };
    for (model, named, change) in [
        ("decide", "tri", json!({"api": "chat"})),
        ("chat", "budget", json!({"enabled": false})),
        ("chat", "budget", json!({"api": "systemone"})),
    ] {
        let outcome = home.save_catalogue(false, |d| {
            let at = index(d, model);
            for (field, value) in change.as_object().unwrap() {
                d["models"][at][field] = value.clone();
            }
        });
        // Switching a role's model is refused by the roles first.
        match outcome {
            Err(AdminError::Refused(errors)) if errors[0].code != "model_in_use" => {}
            outcome => in_use(outcome, named),
        }
    }
    assert_eq!(home.files(), before);
}

fn announcing(ids: &[&str]) -> ResponseTemplate {
    let data: Vec<Value> = ids
        .iter()
        .map(|id| json!({"id": id, "context_length": 32000, "supported_parameters": ["tools"]}))
        .collect();
    ResponseTemplate::new(200).set_body_json(json!({ "data": data }))
}

// Given a declared model its provider answers for but never lists, and one it used to list
// When the listing is refreshed several times
// Then only the one that was listed is gone, for as long as it stays absent; a proxy's sizes are
//   claims the owner confirms
#[tokio::test]
async fn only_a_model_that_was_once_announced_can_be_gone() {
    let server = MockServer::start().await;
    let mut models = runtime_models();
    models["providers"]["local"] =
        json!({"base_url": format!("{}/v1", server.uri()), "proxy": true});
    let home = home_with(models, runtime_config());
    home.admin.store_key("local", "sk-value").unwrap();
    let listed = async |ids: &[&str]| {
        server.reset().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(announcing(ids))
            .mount(&server)
            .await;
        let discovery = home.admin.discover("local").await.unwrap();
        (discovery, home.admin.state().unwrap().gone)
    };

    let (first, gone) = listed(&["other"]).await;
    assert!(gone.is_empty(), "never announced is not gone");
    assert_eq!(first.new, ["other"]);
    let model = &first.models[0];
    assert_eq!(
        (
            model.context_window,
            model.proxy_context_window,
            model.supports_tools
        ),
        (None, Some(32000), false)
    );
    let (second, _) = listed(&["chat"]).await;
    assert!(second.models[0].declared);
    assert_eq!(second.gone, ["other"]);
    for _ in 0..2 {
        assert_eq!(listed(&["other"]).await.1, ["local/chat"]);
    }
    assert!(listed(&["chat"]).await.1.is_empty(), "it came back");
}

// Given an approved workflow on a decision model the host does not offer a destination for
// When the owner replaces the model
// Then it is listed only as not changed, the roles still moved; replacing a model by itself writes
//   nothing
#[tokio::test]
async fn a_workflow_whose_proposal_is_refused_is_not_reported_as_changed() {
    let home = home();
    home.approve_workflow("tri").await;
    let revision = home.revision();
    let itself = home.admin.replace(DECIDE, DECIDE, None, &revision).await;
    let Err(AdminError::Refused(errors)) = itself else {
        panic!("replacing a model by itself was accepted");
    };
    assert_eq!(errors[0].code, "same_model");
    assert_eq!(home.revision(), revision);

    home.engine
        .set_models(std::sync::Arc::new(Offered(vec![DECIDE])));
    let result = home
        .admin
        .replace(DECIDE, OTHER, None, &revision)
        .await
        .unwrap();

    assert!(result.changed.workflows.is_empty());
    assert!(result.proposals.is_empty());
    assert_eq!(result.changed.roles, ["layers.instinct"]);
    let excluded: Vec<_> = result
        .not_changed
        .iter()
        .map(|kept| (kept.workflow.as_str(), kept.reason))
        .collect();
    assert_eq!(excluded, [("tri", "proposal_refused")]);
    let state = home.admin.state().unwrap();
    assert_eq!(state.assignments.layers["instinct"].model, OTHER);
}
