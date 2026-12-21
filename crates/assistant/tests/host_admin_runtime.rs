//! Administration saves against the runtime's own rules, with the real host and real files.
//!
//! The admin document's validation is a subset of what the session runtime enforces when it opens
//! a conversation; these tests pin the cases where the subset alone would have accepted a save
//! that leaves a persona unable to start, and the file handling around a save that fails halfway.
//! Every directory is temporary; no provider is contacted.

use std::collections::BTreeMap;

use assistant::AssistantDirs;
use assistant::admin::HostAdmin;
use assistant::personas::Roster;
use assistant_engine::ports::admin::AdminEnvironment;
use assistant_engine::{AdminWrite, CatalogueConsent, Engine, ImportOutcome};
use serde_json::{Value, json};

struct Home {
    _root: tempfile::TempDir,
    dirs: AssistantDirs,
    admin: std::sync::Arc<HostAdmin>,
    engine: Engine,
}

/// A home serving the `budget` and `coordinator` personas, with `models` and `config` on disk.
fn home(models: Value, config: Value) -> Home {
    let root = tempfile::tempdir().unwrap();
    let dirs = AssistantDirs::under(root.path()).unwrap();
    dirs.create().unwrap();
    std::fs::write(
        dirs.models_path(),
        serde_json::to_vec_pretty(&models).unwrap(),
    )
    .unwrap();
    std::fs::write(
        dirs.config_dir.join("config.json"),
        serde_json::to_vec_pretty(&config).unwrap(),
    )
    .unwrap();
    let conversations: BTreeMap<String, std::path::PathBuf> = ["budget", "coordinator"]
        .into_iter()
        .map(|persona| {
            (
                persona.to_owned(),
                dirs.data_dir.join(format!("{persona}.db")),
            )
        })
        .collect();
    let admin = std::sync::Arc::new(HostAdmin::new(
        dirs.config_dir.clone(),
        dirs.models_path(),
        dirs.personas_dir.clone(),
        Roster::load(&dirs.personas_dir).unwrap(),
        conversations,
    ));
    let engine = Engine::open(dirs.engine_db()).unwrap();
    engine.set_personas(["coordinator", "budget"]);
    engine.set_admin_environment(admin.clone());
    Home {
        _root: root,
        dirs,
        admin,
        engine,
    }
}

fn runtime_models() -> Value {
    json!({
        "providers": {"local": {"base_url": "http://127.0.0.1:9/v1", "api_key_env": "ADMIN_RUNTIME_KEY"}},
        "models": {
            "local/chat": {"provider": "local", "model": "chat", "api": "chat",
                           "supports_tools": true,
                           "variants": {"high": {"reasoning_effort": "high"}}},
            "local/decide": {"provider": "local", "model": "decide", "api": "systemone"}
        }
    })
}

fn runtime_config() -> Value {
    json!({
        "default_agent": "assistant",
        "agents": {"assistant": {"model": "local/chat"}},
        "layers": {"instinct": "local/decide"},
        "tui": {"theme": "dark"}
    })
}

/// The imported home's assignments document with `edit` applied.
fn assignments_with(home: &Home, edit: impl FnOnce(&mut Value)) -> (u64, Value) {
    let state = home.engine.admin_state().unwrap();
    let mut document = json!({
        "version": 1,
        "default_agent": state.default_agent,
        "agents": state.agents.iter().map(|a| (a.role.clone(), json!({"model": a.model}))).collect::<serde_json::Map<_, _>>(),
        "layers": state.layers.iter().map(|a| (a.role.clone(), json!({"model": a.model}))).collect::<serde_json::Map<_, _>>(),
    });
    edit(&mut document);
    (state.revision, document)
}

fn refusal(outcome: AdminWrite) -> String {
    match outcome {
        AdminWrite::Refused(errors) => errors
            .into_iter()
            .map(|error| format!("{}: {}", error.code, error.message))
            .collect::<Vec<_>>()
            .join("; "),
        other => panic!("accepted: {other:?}"),
    }
}

// Given an imported home whose personas run on the assistant role
// When a role is put on a decision model, on a variant its model does not offer, or the default
//   agent is moved to a role one persona's sessions do not know
// Then each save is refused with the runtime's reason, and the files keep their bytes
#[tokio::test]
async fn an_assignment_the_session_runtime_would_refuse_is_never_saved() {
    let home = home(runtime_models(), runtime_config());
    assert!(matches!(
        home.engine.import_admin_documents().await.unwrap(),
        ImportOutcome::Imported(_)
    ));
    let before = std::fs::read(home.dirs.config_dir.join("config.json")).unwrap();

    let (revision, decision) = assignments_with(&home, |document| {
        document["agents"]["assistant"]["model"] = json!("local/decide");
    });
    let message = refusal(
        home.engine
            .write_assignments(revision, decision)
            .await
            .unwrap(),
    );
    assert!(message.starts_with("runtime_refused"), "{message}");
    assert!(message.contains("required API 'chat'"), "{message}");

    let (revision, variant) = assignments_with(&home, |document| {
        document["agents"]["assistant"]["variant"] = json!("turbo");
    });
    let message = refusal(
        home.engine
            .write_assignments(revision, variant)
            .await
            .unwrap(),
    );
    assert!(message.contains("invalid variant 'turbo'"), "{message}");

    let (revision, default) = assignments_with(&home, |document| {
        document["agents"]["coordinator"] = json!({"model": "local/chat"});
        document["default_agent"] = json!("coordinator");
    });
    let message = refusal(
        home.engine
            .write_assignments(revision, default)
            .await
            .unwrap(),
    );
    assert!(message.contains("persona budget"), "{message}");
    assert!(!message.contains("persona coordinator"), "{message}");

    assert_eq!(
        std::fs::read(home.dirs.config_dir.join("config.json")).unwrap(),
        before
    );
}

// Given a home whose config.json cannot be edited (not a JSON object)
// When a catalogue is saved
// Then models.json is untouched: both files are prepared before either is replaced
#[tokio::test]
async fn a_config_file_that_cannot_be_edited_leaves_the_catalogue_file_intact() {
    let home = home(runtime_models(), runtime_config());
    home.engine.import_admin_documents().await.unwrap();
    let state = home.engine.admin_state().unwrap();
    let models_before = std::fs::read(home.dirs.models_path()).unwrap();
    std::fs::write(home.dirs.config_dir.join("config.json"), b"[1, 2]").unwrap();

    let catalogue = json!({
        "version": 1,
        "providers": {"local": {"base_url": "http://127.0.0.1:9/v1", "api_key_env": "ADMIN_RUNTIME_KEY",
                                "label": "renamed"}},
        "models": [
            {"provider": "local", "model": "chat", "supports_tools": true,
             "variants": {"high": {"reasoning_effort": "high"}}},
            {"provider": "local", "model": "decide", "api": "systemone"}
        ]
    });
    let outcome = home
        .engine
        .write_catalogue(state.revision, catalogue, CatalogueConsent::default())
        .await
        .unwrap();
    let message = refusal(outcome);
    assert!(message.contains("not a JSON object"), "{message}");
    assert_eq!(
        std::fs::read(home.dirs.models_path()).unwrap(),
        models_before
    );
    assert_eq!(home.engine.admin_state().unwrap().revision, state.revision);
}

// Given a save that installed its files and then stopped before the database commit
// When the host starts again
// Then the files are rewritten from what the database holds and the journal is gone
#[tokio::test]
async fn a_save_interrupted_after_the_files_is_repaired_at_the_next_start() {
    let home = home(runtime_models(), runtime_config());
    home.engine.import_admin_documents().await.unwrap();
    let committed = std::fs::read(home.dirs.models_path()).unwrap();

    // Install a catalogue the database never receives, as a crash right after the files would.
    let mut models = runtime_models();
    models["providers"]["local"]["base_url"] = json!("http://127.0.0.1:10/v1");
    let config =
        json!({"default_agent": "assistant", "agents": {"assistant": {"model": "local/chat"}}});
    home.admin.install_documents(&models, &config).unwrap();
    assert_ne!(std::fs::read(home.dirs.models_path()).unwrap(), committed);
    assert!(home.admin.interrupted_save().is_some());

    assert_eq!(
        home.engine.import_admin_documents().await.unwrap(),
        ImportOutcome::AlreadyHeld
    );
    let repaired: Value =
        serde_json::from_slice(&std::fs::read(home.dirs.models_path()).unwrap()).unwrap();
    assert_eq!(
        repaired["providers"]["local"]["base_url"],
        "http://127.0.0.1:9/v1"
    );
    assert!(home.admin.interrupted_save().is_none());
    assert!(home.engine.admin_state().unwrap().files_in_sync);
    // The other client's keys of config.json survived the repair.
    let settings: Value =
        serde_json::from_slice(&std::fs::read(home.dirs.config_dir.join("config.json")).unwrap())
            .unwrap();
    assert_eq!(settings["tui"]["theme"], "dark");
}

// Given runtime files the provider crate refuses (a zero message budget) but the admin document
//   would read
// When the first import runs
// Then nothing is adopted, the reason is reported, and the files keep their bytes
#[tokio::test]
async fn files_the_runtime_refuses_are_reported_and_never_adopted() {
    let mut models = runtime_models();
    models["models"]["local/chat"]["max_message_tokens"] = json!(0);
    let home = home(models, runtime_config());
    let before = std::fs::read(home.dirs.models_path()).unwrap();
    let ImportOutcome::NotImportable(problem) = home.engine.import_admin_documents().await.unwrap()
    else {
        panic!("adopted files the runtime refuses");
    };
    assert!(problem.contains("runtime would refuse"), "{problem}");
    let state = home.engine.admin_state().unwrap();
    assert_eq!(state.revision, 0);
    assert_eq!(state.import_problem.as_deref(), Some(problem.as_str()));
    assert_eq!(std::fs::read(home.dirs.models_path()).unwrap(), before);
}

// Given a save interrupted after its files, and a configuration directory the repair cannot write
// When the host starts
// Then the repair fails loudly and the journal still holds the bytes from before the interrupted
//   save, so a later start can still repair; nothing deletes or overwrites it on the way
#[cfg(unix)]
#[tokio::test]
async fn a_repair_that_cannot_write_keeps_the_journal() {
    use std::os::unix::fs::PermissionsExt;
    let home = home(runtime_models(), runtime_config());
    home.engine.import_admin_documents().await.unwrap();
    let committed = std::fs::read(home.dirs.models_path()).unwrap();
    let mut models = runtime_models();
    models["providers"]["local"]["base_url"] = json!("http://127.0.0.1:10/v1");
    let config =
        json!({"default_agent": "assistant", "agents": {"assistant": {"model": "local/chat"}}});
    home.admin.install_documents(&models, &config).unwrap();
    let journal = home.admin.interrupted_save().unwrap();
    assert_eq!(journal.catalogue.as_deref(), Some(committed.as_slice()));

    let dir = home.dirs.config_dir.clone();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let repaired = home.engine.import_admin_documents().await;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(repaired.is_err(), "{repaired:?}");
    assert_eq!(home.admin.interrupted_save(), Some(journal));

    // Writable again: the next start repairs from the database and settles the journal.
    home.engine.import_admin_documents().await.unwrap();
    let repaired: Value =
        serde_json::from_slice(&std::fs::read(home.dirs.models_path()).unwrap()).unwrap();
    assert_eq!(
        repaired["providers"]["local"]["base_url"],
        "http://127.0.0.1:9/v1"
    );
    assert!(home.engine.admin_state().unwrap().files_in_sync);
    assert!(home.admin.interrupted_save().is_none());
}

// Given a save journal that exists but cannot be read
// When the owner saves
// Then the save is refused and the journal keeps its bytes: it may be the only copy of the files
//   from before an interrupted save
#[tokio::test]
async fn an_unreadable_journal_blocks_saves_and_is_kept() {
    let home = home(runtime_models(), runtime_config());
    home.engine.import_admin_documents().await.unwrap();
    let journal = home.dirs.config_dir.join(".admin-save.json");
    std::fs::write(&journal, b"{").unwrap();
    let models_before = std::fs::read(home.dirs.models_path()).unwrap();
    let (revision, document) = assignments_with(&home, |document| {
        document["agents"]["coordinator"] = json!({"model": "local/chat"});
    });
    let message = refusal(
        home.engine
            .write_assignments(revision, document)
            .await
            .unwrap(),
    );
    assert!(message.contains("cannot be read"), "{message}");
    assert_eq!(std::fs::read(&journal).unwrap(), b"{");
    assert_eq!(
        std::fs::read(home.dirs.models_path()).unwrap(),
        models_before
    );
}

// Given a save journal that exists but cannot be read, and files that agree with the database
// When the host starts (the journal is repaired before the personas read their files)
// Then the start goes on and the journal keeps its bytes for the owner, as it always did; neither
//   runtime file is touched
#[tokio::test]
async fn an_unreadable_journal_never_stops_the_start_and_is_kept() {
    let home = home(runtime_models(), runtime_config());
    home.engine.import_admin_documents().await.unwrap();
    let journal = home.dirs.config_dir.join(".admin-save.json");
    std::fs::write(&journal, b"{").unwrap();
    let files = [
        home.dirs.models_path(),
        home.dirs.config_dir.join("config.json"),
    ];
    let bytes = files.each_ref().map(|file| std::fs::read(file).unwrap());

    home.engine
        .recover_admin_files(&*home.admin)
        .expect("an unreadable journal stopped the start");
    home.engine
        .import_admin_documents()
        .await
        .expect("an unreadable journal stopped the import");

    assert_eq!(std::fs::read(&journal).unwrap(), b"{");
    assert_eq!(
        files.each_ref().map(|file| std::fs::read(file).unwrap()),
        bytes
    );
}
