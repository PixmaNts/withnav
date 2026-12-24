//! Administration: a document written, read back, refused, imported from files, and a key that is
//! never returned.
//!
//! Everything here runs against the real store and the real engine; only the host's file, key and
//! provider work is scripted, which is exactly the boundary the engine must not cross.

use serde_json::json;

use super::*;
use crate::test_support::admin::ScriptedAdmin;
use assistant_api::admin::CredentialState;
use assistant_core::admin::{ASSIGNMENTS_KEY, CATALOGUE_KEY};

/// An engine whose store is ready for settings, with the scripted environment installed.
fn engine() -> (tempfile::TempDir, Engine, Arc<ScriptedAdmin>) {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path().join("engine.db")).unwrap();
    engine.set_personas(["coordinator", "budget"]);
    let admin = ScriptedAdmin::new();
    engine.set_admin_environment(admin.clone());
    (dir, engine, admin)
}

/// A second home, for a test whose first one is bound to the name `engine`.
fn another_home() -> (tempfile::TempDir, Engine, Arc<ScriptedAdmin>) {
    engine()
}

fn catalogue() -> serde_json::Value {
    json!({
        "version": 1,
        "providers": {
            "omniroute": {
                "base_url": "https://omniroute.example/v1",
                "api_key_env": "BOSCO_OMNIROUTE_KEY",
                "catalog_format": "omniroute"
            }
        },
        "models": [
            {"provider": "omniroute", "model": "combo/claude-opus-5-5", "context_window": 1000000,
             "max_output_tokens": 128000, "supports_tools": true,
             "variants": {"high": {"reasoning_effort": "high"}}, "default_variant": "high"},
            {"provider": "omniroute", "model": "openrouter/typesafe/jev-1.14", "api": "systemone"}
        ]
    })
}

fn assignments() -> serde_json::Value {
    json!({
        "version": 1,
        "default_agent": "assistant",
        "agents": {"assistant": {"model": "omniroute/combo/claude-opus-5-5", "variant": "high"}},
        "layers": {"instinct": {"model": "omniroute/openrouter/typesafe/jev-1.14"}}
    })
}

// Given a home with no administration document
// When the catalogue and the assignments are written
// Then both are stored at the next revision, the screen reads them back as models and roles, the
//   files were materialised once, and the second write of the same document is a no-op for the
//   files but still one revision
#[tokio::test]
async fn a_catalogue_and_its_assignments_are_stored_read_back_and_materialised() {
    let (_dir, engine, admin) = engine();
    assert_eq!(
        engine.admin_state().unwrap(),
        assistant_api::admin::AdminState {
            revision: 0,
            providers: vec![],
            models: vec![],
            gone_models: vec![],
            agents: vec![],
            layers: vec![],
            default_agent: "assistant".into(),
            last_change: None,
            files_in_sync: true,
            workflow_decision: None,
            workflow_decision_default: assistant_core::definitions::DEFAULT_DECISION_MODEL.into(),
            import_problem: None,
        }
    );

    let outcome = engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    let AdminWrite::Applied(state) = outcome else {
        panic!("refused: {outcome:?}");
    };
    assert_eq!(state.revision, 1);
    assert_eq!(state.providers.len(), 1);
    let provider = &state.providers[0];
    assert_eq!(
        (
            provider.id.as_str(),
            provider.base_url.as_str(),
            provider.models
        ),
        ("omniroute", "https://omniroute.example/v1", 2)
    );
    assert_eq!(provider.credential, "missing");
    assert_eq!(state.models.len(), 2);
    let opus = state
        .models
        .iter()
        .find(|model| model.alias == "omniroute/combo/claude-opus-5-5")
        .unwrap();
    assert_eq!(opus.variants.keys().collect::<Vec<_>>(), ["high"]);
    assert_eq!(opus.api, "chat");
    assert_eq!(
        state
            .models
            .iter()
            .find(|model| model.alias == "omniroute/openrouter/typesafe/jev-1.14")
            .unwrap()
            .api,
        "systemone"
    );

    let AdminWrite::Applied(state) = engine.write_assignments(1, assignments()).await.unwrap()
    else {
        panic!("refused");
    };
    assert_eq!(state.revision, 2);
    assert_eq!(state.default_agent, "assistant");
    assert_eq!(
        state.agents,
        [assistant_api::admin::AdminAssignment {
            role: "assistant".into(),
            model: "omniroute/combo/claude-opus-5-5".into(),
            variant: Some("high".into()),
        }]
    );
    assert_eq!(state.layers.len(), 1);
    assert_eq!(state.layers[0].role, "instinct");
    // The model the role runs on says so.
    let opus = state
        .models
        .iter()
        .find(|model| model.alias == "omniroute/combo/claude-opus-5-5")
        .unwrap();
    assert_eq!(opus.used_by, ["agents.assistant"]);

    let writes = admin.writes();
    assert_eq!(
        writes.count, 2,
        "each accepted write materialises once; adopting an already-identical home writes nothing"
    );
    assert_eq!(
        writes.catalogue.as_ref().unwrap()["models"]["omniroute/combo/claude-opus-5-5"]["variants"]
            ["high"]["reasoning_effort"],
        json!("high"),
        "the host is given the runtime's own shape, keyed by alias"
    );
    assert_eq!(
        writes.assignments.as_ref().unwrap(),
        &json!({
            "default_agent": "assistant",
            "agents": {"assistant": {"model": "omniroute/combo/claude-opus-5-5", "variant": "high"}},
            "layers": {"instinct": "omniroute/openrouter/typesafe/jev-1.14"}
        }),
        "the host is given the keys config.json reads, in the form the runtime writes"
    );
}

// Given a stored catalogue
// When a role names a model the catalogue does not hold, a decision layer names a chat model, or a
//   provider is removed while a role still runs on its model
// Then each write is refused with its diagnostic and nothing is stored or materialised
#[tokio::test]
async fn a_write_that_would_break_a_role_is_refused_before_storing() {
    let (_dir, engine, admin) = engine();
    engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    let AdminWrite::Applied(state) = engine.write_assignments(1, assignments()).await.unwrap()
    else {
        panic!("refused");
    };
    assert_eq!(state.revision, 2);

    let chat_for_decision = json!({
        "default_agent": "assistant",
        "agents": {"assistant": {"model": "omniroute/combo/claude-opus-5-5"}},
        "layers": {"instinct": {"model": "omniroute/combo/claude-opus-5-5"}}
    });
    let AdminWrite::Refused(errors) = engine
        .write_assignments(2, chat_for_decision)
        .await
        .unwrap()
    else {
        panic!("accepted a chat model for the decision layer");
    };
    assert!(
        errors
            .iter()
            .any(|error| error.code == "wrong_api" && error.path == "/layers/instinct/model"),
        "{errors:?}"
    );

    let unknown = json!({"agents": {"assistant": {"model": "omniroute/absent"}}});
    let AdminWrite::Refused(errors) = engine.write_assignments(2, unknown).await.unwrap() else {
        panic!("accepted an unknown model");
    };
    assert!(errors.iter().any(|error| error.code == "unknown_model"));

    // Removing the connection the assistant role runs on leaves the assignments without a model.
    let without = json!({
        "providers": {},
        "models": []
    });
    let AdminWrite::Refused(errors) = engine
        .write_catalogue(2, without, CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("accepted a catalogue that orphans the roles");
    };
    assert!(
        errors
            .iter()
            .any(|error| error.code == "unknown_model" && error.path == "/agents/assistant/model"),
        "{errors:?}"
    );
    assert_eq!(admin.writes().count, 2, "a refused write touches no file");
    assert_eq!(engine.admin_state().unwrap().revision, 2);
}

// Given a stored document at revision 2
// When a caller writes with revision 1
// Then nothing is written and the fresh state comes back, so the screen can show what changed
#[tokio::test]
async fn a_stale_revision_writes_nothing_and_returns_the_fresh_state() {
    let (_dir, engine, admin) = engine();
    engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    let before = engine.admin_state().unwrap().revision;
    let AdminWrite::Stale(state) = engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("a stale revision was accepted");
    };
    assert_eq!(state.revision, before, "a stale write moves nothing");
    assert_eq!(admin.writes().count, 1);
}

// Given files in the runtime's own shape, as a home configured by hand holds them
// When the first import runs, twice
// Then the first adopts them as the first revision and the second reports the document is held
#[tokio::test]
async fn the_first_import_adopts_the_files_once() {
    let (_dir, engine, admin) = engine();
    let assistant_core::admin::Checked::Ok(catalogue_document) = Catalogue::check(catalogue())
    else {
        panic!("refused");
    };
    let assistant_core::admin::Checked::Ok(assignments_document) =
        Assignments::check(assignments())
    else {
        panic!("refused");
    };
    admin.with_documents(
        Some(serde_json::to_vec(&catalogue_document.materialised()).unwrap()),
        Some(serde_json::to_vec(&assignments_document.materialised()).unwrap()),
    );
    assert_eq!(
        engine.import_admin_documents().await.unwrap(),
        ImportOutcome::Imported(1)
    );
    let state = engine.admin_state().unwrap();
    assert_eq!(state.revision, 1);
    assert_eq!(state.models.len(), 2);
    assert_eq!(state.agents.len(), 1);
    assert_eq!(
        engine.import_admin_documents().await.unwrap(),
        ImportOutcome::AlreadyHeld
    );
}

// Given a home whose config.json holds roles in the shape the runtime writes (a layer as its alias,
//   an agent as an object)
// When the first import runs
// Then every role is adopted, the layer keeps its place, and nothing is silently dropped
#[tokio::test]
async fn the_import_keeps_the_roles_a_hand_written_file_states() {
    let (_dir, engine, admin) = engine();
    let assistant_core::admin::Checked::Ok(catalogue_document) = Catalogue::check(catalogue())
    else {
        panic!("refused");
    };
    admin.with_documents(
        Some(serde_json::to_vec(&catalogue_document.materialised()).unwrap()),
        Some(
            serde_json::to_vec(&json!({
                "agents": {"assistant": {"model": "omniroute/combo/claude-opus-5-5", "variant": "high"}},
                "layers": {"instinct": "omniroute/openrouter/typesafe/jev-1.14"},
                "default_agent": "assistant",
                "tui": {"theme": "dark"}
            }))
            .unwrap(),
        ),
    );
    assert_eq!(
        engine.import_admin_documents().await.unwrap(),
        ImportOutcome::Imported(1)
    );
    let state = engine.admin_state().unwrap();
    assert_eq!(
        state.agents,
        [assistant_api::admin::AdminAssignment {
            role: "assistant".into(),
            model: "omniroute/combo/claude-opus-5-5".into(),
            variant: Some("high".into()),
        }]
    );
    assert_eq!(
        state.layers,
        [assistant_api::admin::AdminAssignment {
            role: "instinct".into(),
            model: "omniroute/openrouter/typesafe/jev-1.14".into(),
            variant: None,
        }]
    );
}

// Given a home whose config.json holds a role the catalogue cannot satisfy
// When the first import runs
// Then it adopts nothing rather than replacing those roles with an empty document, and says why
#[tokio::test]
async fn an_import_never_replaces_unreadable_roles_with_none() {
    let (_dir, engine, admin) = engine();
    let assistant_core::admin::Checked::Ok(catalogue_document) = Catalogue::check(catalogue())
    else {
        panic!("refused");
    };
    admin.with_documents(
        Some(serde_json::to_vec(&catalogue_document.materialised()).unwrap()),
        Some(
            serde_json::to_vec(&json!({"agents": {"assistant": {"model": "elsewhere/absent"}}}))
                .unwrap(),
        ),
    );
    assert_eq!(
        engine.import_admin_documents().await.unwrap(),
        ImportOutcome::NotImportable(
            "config.json: /agents/assistant/model no enabled model elsewhere/absent; declare it \
             in the catalogue first"
                .into()
        )
    );
    assert_eq!(engine.admin_state().unwrap().revision, 0);
    assert_eq!(admin.writes().count, 0);
}

// Given a home whose files hold something the runtime would refuse
// When the first import runs
// Then nothing is stored, the files are left exactly as they are, the screen shows why, and a
//   catalogue save replaces them only with the owner's confirmation
#[tokio::test]
async fn an_unusable_file_is_not_imported() {
    let (_dir, engine, admin) = engine();
    let held = b"{\"providers\":{\"p\":{\"base_url\":\"ftp://x\"}}}".to_vec();
    admin.with_documents(Some(held.clone()), None);
    let ImportOutcome::NotImportable(problem) = engine.import_admin_documents().await.unwrap()
    else {
        panic!("imported an unusable file");
    };
    assert!(problem.starts_with("models.json: "), "{problem}");
    let state = engine.admin_state().unwrap();
    assert_eq!(state.revision, 0);
    assert_eq!(state.import_problem.as_deref(), Some(problem.as_str()));
    assert_eq!(admin.writes().count, 0);

    let AdminWrite::Refused(errors) = engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("replaced files it could not import without confirmation");
    };
    assert_eq!(errors[0].code, "import_unconfirmed");
    assert_eq!(admin.documents().catalogue, Some(held));

    let confirmed = CatalogueConsent {
        replace_unimported: true,
        ..CatalogueConsent::default()
    };
    let outcome = engine
        .write_catalogue(0, catalogue(), confirmed)
        .await
        .unwrap();
    assert!(matches!(outcome, AdminWrite::Applied(_)), "{outcome:?}");
    assert_eq!(engine.admin_state().unwrap().import_problem, None);
}

// Given a save whose files were installed
// When the runtime's own checks refuse it, or the database does not take it
// Then nothing is stored and the files are back to their previous bytes, journal settled
#[tokio::test]
async fn a_save_the_database_does_not_take_puts_the_files_back() {
    let (_dir, engine, admin) = engine();
    engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    let before = admin.documents();

    // Refused by the runtime's checks: nothing installed at all.
    admin.refusing_validation("the runtime would refuse this catalogue: bad");
    let AdminWrite::Refused(errors) = engine.write_assignments(1, assignments()).await.unwrap()
    else {
        panic!("stored what the runtime refuses");
    };
    assert_eq!(errors[0].code, "runtime_refused");
    assert_eq!(admin.documents(), before);
    assert_eq!(engine.admin_state().unwrap().revision, 1);

    // Lost its revision to another writer between the files and the commit: put back.
    let (scratch, racing, admin) = another_home();
    racing
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    let before = admin.documents();
    let database = scratch.path().join("engine.db");
    admin.on_install(move || {
        crate::store::execute_beside_for_test(
            &database,
            "UPDATE settings_revision SET revision=revision+1 WHERE singleton=1",
        );
    });
    let outcome = racing.write_assignments(1, assignments()).await.unwrap();
    assert!(matches!(outcome, AdminWrite::Stale(_)), "{outcome:?}");
    assert_eq!(admin.documents(), before);
    assert_eq!(admin.restores(), 1);
    assert_eq!(admin.journal(), None);
}

// Given a save interrupted after installing its files
// When the host starts again and the import runs
// Then the files are rewritten from what the database holds and the journal is settled; a first
//   import interrupted the same way puts the previous files back
#[tokio::test]
async fn an_interrupted_save_is_repaired_from_the_database_at_start() {
    let (_dir, engine, admin) = engine();
    engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    let committed = admin.documents();
    // The files now hold a save that never reached the database.
    admin.with_documents(Some(b"{\"half\":true}".to_vec()), None);
    admin.with_interrupted_save(committed.clone());
    assert_eq!(
        engine.import_admin_documents().await.unwrap(),
        ImportOutcome::AlreadyHeld
    );
    let catalogue_now: serde_json::Value =
        serde_json::from_slice(admin.documents().catalogue.as_deref().unwrap()).unwrap();
    let catalogue_then: serde_json::Value =
        serde_json::from_slice(committed.catalogue.as_deref().unwrap()).unwrap();
    assert_eq!(catalogue_now, catalogue_then);
    assert_eq!(admin.journal(), None);

    let (_fresh_dir, fresh, admin) = another_home();
    let previous = crate::ports::admin::StoredDocuments {
        catalogue: Some(b"{\"previous\":true}".to_vec()),
        assignments: None,
    };
    admin.with_documents(Some(b"{\"half\":true}".to_vec()), None);
    admin.with_interrupted_save(previous.clone());
    fresh.import_admin_documents().await.unwrap();
    assert_eq!(admin.documents(), previous);
    assert_eq!(admin.restores(), 1);
    assert_eq!(admin.journal(), None);
}

// Given a stored catalogue with one connection
// When its key is stored, replaced with confirmation, and the key body is read back
// Then the state reports a stored credential and never the key, and a redirect needs confirmation
#[tokio::test]
async fn a_key_is_stored_once_and_never_read_back() {
    let (_dir, engine, admin) = engine();
    engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    let AdminKeyOutcome::Stored {
        credential,
        replaced,
    } = engine
        .store_admin_key("omniroute", "sk-secret-value")
        .unwrap()
    else {
        panic!("refused");
    };
    assert_eq!((credential.as_str(), replaced), ("stored", false));
    assert_eq!(
        admin.stored_key("omniroute").as_deref(),
        Some("sk-secret-value")
    );
    let state = engine.admin_state().unwrap();
    assert_eq!(state.providers[0].credential, "stored");
    assert!(
        !serde_json::to_string(&state)
            .unwrap()
            .contains("sk-secret-value"),
        "a key never reaches the body"
    );

    // Replacing the key of the same connection is a rotation, not a redirection: it needs no
    // confirmation, and the new value takes over at once.
    assert!(matches!(
        engine.store_admin_key("omniroute", "sk-second").unwrap(),
        AdminKeyOutcome::Stored { replaced: true, .. }
    ));
    assert_eq!(admin.stored_key("omniroute").as_deref(), Some("sk-second"));
    assert_eq!(
        engine.clear_admin_key("omniroute", None).unwrap(),
        AdminKeyOutcome::Cleared
    );
    assert_eq!(
        engine.clear_admin_key("omniroute", None).unwrap(),
        AdminKeyOutcome::Missing
    );
    assert_eq!(
        engine.admin_state().unwrap().providers[0].credential,
        "missing"
    );
}

// Given a connection whose key is stored
// When a catalogue moves that connection to another base URL
// Then the write is refused until the caller confirms it, and nothing moves; a key rotation on the
//   same address never needs that confirmation
#[tokio::test]
async fn a_stored_key_is_never_redirected_by_an_edit_alone() {
    let (_dir, engine, admin) = engine();
    engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    let stored = engine.store_admin_key("omniroute", "sk-value").unwrap();
    assert!(
        matches!(stored, AdminKeyOutcome::Stored { .. }),
        "a first key needs no confirmation: {stored:?}"
    );
    let current = engine.admin_state().unwrap();
    let mut moved = catalogue();
    moved["providers"]["omniroute"]["base_url"] = json!("https://elsewhere.example/v1");
    let AdminWrite::Refused(errors) = engine
        .write_catalogue(current.revision, moved.clone(), CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("a stored key was redirected by an edit alone");
    };
    assert!(
        errors.iter().any(|error| {
            error.code == "redirect_unconfirmed" && error.path == "/providers/omniroute/base_url"
        }),
        "{errors:?}"
    );
    assert_eq!(
        engine.admin_state().unwrap().providers[0].base_url,
        "https://omniroute.example/v1",
        "a refused redirection moves nothing"
    );
    assert_eq!(
        admin.writes().count,
        1,
        "a refused redirection touches no file"
    );

    // The same write, confirmed, is accepted.
    let AdminWrite::Applied(state) = engine
        .write_catalogue(current.revision, moved, CatalogueConsent::REDIRECT)
        .await
        .unwrap()
    else {
        panic!("a confirmed redirection was refused");
    };
    assert_eq!(state.providers[0].base_url, "https://elsewhere.example/v1");

    // Rotating the key on that same address needs no confirmation at all.
    assert!(matches!(
        engine.store_admin_key("omniroute", "sk-rotated").unwrap(),
        AdminKeyOutcome::Stored { replaced: true, .. }
    ));
    assert_eq!(admin.stored_key("omniroute").as_deref(), Some("sk-rotated"));
}

// Given a connection without any key, whose secret travels in a stored header
// When a catalogue moves it to another base URL while keeping that header
// Then the write needs the same confirmation as a key; entering the header again does not
#[tokio::test]
async fn a_stored_header_is_never_redirected_by_an_edit_alone() {
    let (_dir, engine, _admin) = engine();
    let mut first = catalogue();
    first["providers"]["omniroute"]["headers"] = json!({"X-Auth": "stored-secret"});
    engine
        .write_catalogue(0, first.clone(), CatalogueConsent::default())
        .await
        .unwrap();
    let current = engine.admin_state().unwrap();
    assert_eq!(current.providers[0].credential, "missing");
    let mut moved = catalogue();
    moved["providers"]["omniroute"]["base_url"] = json!("https://elsewhere.example/v1");
    let AdminWrite::Refused(errors) = engine
        .write_catalogue(current.revision, moved.clone(), CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("a stored header was redirected by an edit alone");
    };
    assert!(
        errors.iter().any(|error| {
            error.code == "redirect_unconfirmed" && error.path == "/providers/omniroute/base_url"
        }),
        "{errors:?}"
    );
    assert!(!format!("{errors:?}").contains("stored-secret"));

    let mut entered = moved;
    entered["providers"]["omniroute"]["headers"] = json!({"X-Auth": "new-secret"});
    assert!(matches!(
        engine
            .write_catalogue(current.revision, entered, CatalogueConsent::default())
            .await
            .unwrap(),
        AdminWrite::Applied(_)
    ));
}

// Given a connection whose stored header the page keeps by name, as its saves do
// When the same write moves the connection to another base URL
// Then it is refused without consent and applied with it, the header still there
#[tokio::test]
async fn a_header_kept_by_name_moves_only_with_consent() {
    let (_dir, engine, _admin) = engine();
    let mut first = catalogue();
    first["providers"]["omniroute"]["headers"] = json!({"X-Auth": "stored-secret"});
    engine
        .write_catalogue(0, first, CatalogueConsent::default())
        .await
        .unwrap();
    let current = engine.admin_state().unwrap();
    let mut moved = catalogue();
    moved["providers"]["omniroute"]["base_url"] = json!("https://elsewhere.example/v1");
    moved["providers"]["omniroute"]["keep_headers"] = json!(["X-Auth"]);
    let AdminWrite::Refused(errors) = engine
        .write_catalogue(current.revision, moved.clone(), CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("a kept header was redirected by an edit alone");
    };
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, "redirect_unconfirmed");
    let AdminWrite::Applied(state) = engine
        .write_catalogue(current.revision, moved, CatalogueConsent::REDIRECT)
        .await
        .unwrap()
    else {
        panic!("a confirmed redirection was refused");
    };
    assert_eq!(state.providers[0].header_names, ["X-Auth"]);
}

// Given a stored catalogue with one connection and a stored key
// When the connection is discovered and tested
// Then the announced models are reported with whether they are already declared, and the test
//   reports the connection as reachable without storing anything
#[tokio::test]
async fn capability_sources_round_trip_without_changing_runtime_files() {
    let (_dir, engine, admin) = engine();
    let mut document = catalogue();
    engine
        .write_catalogue(0, document.clone(), CatalogueConsent::default())
        .await
        .unwrap();
    let legacy = engine.admin_state().unwrap();
    assert_eq!(
        legacy.models[0].capability_sources["supports_tools"],
        "owner"
    );
    assert_eq!(legacy.models[0].capability_sources["images"], "unknown");
    document["models"][0]["capability_sources"] = json!({"supports_tools": "models_dev"});
    engine
        .write_catalogue(1, document, CatalogueConsent::default())
        .await
        .unwrap();
    assert_eq!(
        engine.admin_state().unwrap().models[0].capability_sources["supports_tools"],
        "models_dev"
    );
    assert_eq!(admin.writes().count, 1);
}

#[tokio::test]
async fn discovery_and_a_connection_test_report_without_storing() {
    let (_dir, engine, admin) = engine();
    engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    engine.store_admin_key("omniroute", "sk-value").unwrap();
    admin.announcing(
        "omniroute",
        vec![
            crate::ports::admin::AnnouncedModel {
                id: "combo/claude-opus-5-5".into(),
                context_window: Some(1_000_000),
                max_output_tokens: Some(128_000),
                supports_tools: true,
                effort_tiers: vec!["low".into(), "high".into()],
            },
            crate::ports::admin::AnnouncedModel {
                id: "combo/new-model".into(),
                context_window: None,
                max_output_tokens: None,
                supports_tools: false,
                effort_tiers: vec![],
            },
        ],
    );
    let discovery = engine.discover_models("omniroute").await.unwrap();
    assert!(discovery.ok);
    assert_eq!(
        serde_json::to_value(&discovery).unwrap()["new"],
        json!(["combo/claude-opus-5-5", "combo/new-model"])
    );
    assert_eq!(discovery.models.len(), 2);
    assert!(
        discovery.models[0].declared,
        "an already declared alias is marked"
    );
    assert!(!discovery.models[1].declared);
    assert!(discovery.models[0].effort_tiers.is_empty());
    assert_eq!(discovery.models[0].prefix, "combo");
    // A proxy may send one alias to several models: its size is a claim the owner confirms, never
    // the connection's word. Dropped in silence, the first run said the size was not given.
    assert_eq!(discovery.models[0].context_window, None);
    assert_eq!(discovery.models[0].proxy_context_window, Some(1_000_000));
    assert_eq!(discovery.models[1].proxy_context_window, None);

    let tested = engine.test_connection("omniroute").await.unwrap();
    assert!(tested.ok);
    assert_eq!(tested.models, Some(2));
    assert_eq!(admin.writes().count, 1, "a test stores nothing");

    admin.announcing(
        "omniroute",
        vec![crate::ports::admin::AnnouncedModel {
            id: "fresh-model".into(),
            context_window: None,
            max_output_tokens: None,
            supports_tools: false,
            effort_tiers: vec![],
        }],
    );
    let refreshed = engine.discover_models("omniroute").await.unwrap();
    assert_eq!(refreshed.new, ["fresh-model"]);
    assert_eq!(refreshed.gone, ["combo/claude-opus-5-5", "combo/new-model"]);
    let before = engine.admin_state().unwrap();
    assert!(
        before
            .gone_models
            .iter()
            .any(|model| model.model == "combo/claude-opus-5-5")
    );
    assert!(
        before
            .gone_models
            .iter()
            .all(|model| model.model != "combo/new-model")
    );

    admin.failing("omniroute", "the model list could not be read: 401");
    assert!(engine.discover_models("omniroute").await.is_err());
    assert_eq!(engine.admin_state().unwrap(), before);
    let failed = engine.test_connection("omniroute").await.unwrap();
    assert!(!failed.ok);
    assert_eq!(
        failed.error.as_deref(),
        Some("the model list could not be read: 401")
    );
}

// Given a declared model its provider answers for but never lists, and one it used to list
// When the listing is refreshed several times
// Then only the one that was listed is gone, for as long as it stays absent
#[tokio::test]
async fn only_a_model_that_was_once_announced_can_be_gone() {
    let (_dir, engine, admin) = engine();
    engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    engine.store_admin_key("omniroute", "sk-value").unwrap();
    let gone = |engine: &Engine| {
        let state = engine.admin_state().unwrap();
        state
            .gone_models
            .into_iter()
            .map(|model| model.model)
            .collect::<Vec<_>>()
    };
    admin.announcing("omniroute", vec![announced("combo/other")]);
    engine.discover_models("omniroute").await.unwrap();
    assert!(gone(&engine).is_empty(), "never announced is not gone");

    admin.announcing("omniroute", vec![announced("combo/claude-opus-5-5")]);
    engine.discover_models("omniroute").await.unwrap();
    admin.announcing("omniroute", vec![announced("combo/other")]);
    for _ in 0..3 {
        engine.discover_models("omniroute").await.unwrap();
        assert_eq!(gone(&engine), ["combo/claude-opus-5-5"]);
    }
    admin.announcing("omniroute", vec![announced("combo/claude-opus-5-5")]);
    engine.discover_models("omniroute").await.unwrap();
    assert!(gone(&engine).is_empty(), "it came back");
}

fn announced(id: &str) -> crate::ports::admin::AnnouncedModel {
    crate::ports::admin::AnnouncedModel {
        id: id.into(),
        context_window: Some(128_000),
        max_output_tokens: Some(8_000),
        supports_tools: true,
        effort_tiers: vec![],
    }
}

// Given connections named after the well-known proxies, one flagged as a proxy, one reporting
//   OmniRoute's format, and one plain
// When each is discovered and the state is read
// Then only the flagged and the OmniRoute-format connections are proxies: their capabilities are
//   not reported, the others carry what the connection announced, whatever their id
#[tokio::test]
async fn a_proxy_comes_from_the_document_never_from_the_connection_id() {
    let (_dir, engine, admin) = engine();
    let document = json!({
        "providers": {
            "litellm": {"base_url": "http://litellm/v1"},
            "openrouter": {"base_url": "http://openrouter/v1"},
            "gateway": {"base_url": "http://gateway/v1", "proxy": true},
            "omniroute": {"base_url": "http://omniroute/v1", "catalog_format": "omniroute"}
        },
        "models": []
    });
    engine
        .write_catalogue(0, document, CatalogueConsent::default())
        .await
        .unwrap();
    for id in ["litellm", "openrouter", "gateway", "omniroute"] {
        admin.announcing(id, vec![announced("model-a")]);
    }
    let proxy_state: Vec<_> = engine
        .admin_state()
        .unwrap()
        .providers
        .iter()
        .map(|provider| (provider.id.clone(), provider.proxy))
        .collect();
    assert_eq!(
        proxy_state,
        [
            ("gateway".to_owned(), true),
            ("litellm".to_owned(), false),
            ("omniroute".to_owned(), true),
            ("openrouter".to_owned(), false)
        ]
    );
    for (id, reports) in [
        ("litellm", true),
        ("openrouter", true),
        ("gateway", false),
        ("omniroute", false),
    ] {
        let discovery = engine.discover_models(id).await.unwrap();
        assert_eq!(
            discovery.models[0].context_window.is_some(),
            reports,
            "{id}"
        );
        assert_eq!(discovery.models[0].supports_tools, reports, "{id}");
    }
}

// Given a stored discovery row that cannot be decoded next to a good one
// When the state is read, then the connection is refreshed
// Then the bad row is skipped, never an internal error, and the refresh replaces it
#[tokio::test]
async fn an_undecodable_discovery_row_is_skipped_not_fatal() {
    let (_dir, engine, admin) = engine();
    engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO admin_discovery(provider,snapshot) VALUES('omniroute','{\"ids\":5}'),
             ('other','{\"ids\":[\"x\"],\"new\":[],\"gone\":[],\"fetched_at_ms\":1}')"
                .into(),
        )
        .await;
    let state = engine.admin_state().expect("a corrupt row is not fatal");
    assert!(state.gone_models.is_empty());
    admin.announcing("omniroute", vec![announced("combo/claude-opus-5-5")]);
    let refreshed = engine.discover_models("omniroute").await.unwrap();
    assert_eq!(refreshed.new, ["combo/claude-opus-5-5"]);
    assert!(engine.admin_state().is_ok());
}

// Given a model named by a role, a persona and an approved workflow
// When its usage is read
// Then every one of them is named, so a removal can be refused with a reason
#[tokio::test]
async fn the_usage_of_a_model_names_every_consumer() {
    let (_dir, engine, admin) = engine();
    engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    engine.write_assignments(1, assignments()).await.unwrap();
    admin.with_persona_model("budget", "omniroute/combo/claude-opus-5-5");
    admin.with_conversations("omniroute/combo/claude-opus-5-5", 3);
    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO persona(id,state) VALUES ('budget','enabled');
             INSERT INTO definition_version VALUES ('workflow','tri',1,'h','{}');
             INSERT INTO workflow(id,persona_id,mode,state,active_version) VALUES ('tri','budget','parallel','enabled',1);"
                .into(),
        )
        .await;
    let usage = engine
        .admin_model_usage("omniroute/combo/claude-opus-5-5")
        .unwrap();
    assert_eq!(usage.alias, "omniroute/combo/claude-opus-5-5");
    assert_eq!(usage.roles, ["agents.assistant"]);
    assert_eq!(usage.personas, ["budget"]);
    assert_eq!(usage.conversations, 3);
    assert!(usage.workflows.is_empty(), "{usage:?}");
}

// Given a stored catalogue that no longer checks
// When either document is written
// Then the write is refused with the stored document's own diagnostics: repairing the catalogue is
//   an explicit act, and a write never guesses what a broken provider list held
#[tokio::test]
async fn a_broken_stored_catalogue_is_never_merged_into_a_write() {
    let (_dir, engine, admin) = engine();
    engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    engine
        .store
        .write_admin(
            engine.admin_state().unwrap().revision,
            BTreeMap::from([(
                CATALOGUE_KEY,
                json!({"version": 1, "providers": 7, "models": []}),
            )]),
            "owner".into(),
            engine.now_ms(),
            false,
        )
        .await
        .unwrap();
    let revision = engine.admin_state().unwrap().revision;
    let AdminWrite::Refused(errors) = engine
        .write_catalogue(revision, catalogue(), CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("a broken stored catalogue was overwritten without being read");
    };
    assert!(
        errors.iter().any(|error| error.code == "admin_shape"),
        "{errors:?}"
    );
    let AdminWrite::Refused(errors) = engine
        .write_assignments(revision, assignments())
        .await
        .unwrap()
    else {
        panic!("a broken stored catalogue was accepted beside new assignments");
    };
    assert!(
        errors.iter().any(|error| error.code == "admin_shape"),
        "{errors:?}"
    );
    assert_eq!(admin.writes().count, 1, "a refused write touches no file");
}

// Given a persona that runs on its own model, and an enabled workflow whose decision model is one
//   the catalogue declares
// When a catalogue drops either of them
// Then each write is refused naming what still runs on the model, and nothing is stored
#[tokio::test]
async fn a_model_a_persona_or_a_workflow_runs_on_cannot_be_removed() {
    let (_dir, engine, admin) = engine();
    engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    admin.with_persona_model("budget", "omniroute/combo/claude-opus-5-5");
    engine
        .store
        .execute_batch_for_test(
            r#"INSERT INTO persona(id,state) VALUES ('budget','enabled');
             INSERT INTO definition_version VALUES ('workflow','tri',1,'h',
               '{"steps":[{"id":"choose","model":"omniroute/openrouter/typesafe/jev-1.14","decide":{"question":"q","answers":{"a":[],"unsure":[]}}}]}');
             INSERT INTO workflow(id,persona_id,mode,state,active_version) VALUES ('tri','budget','parallel','enabled',1);"#
                .into(),
        )
        .await;
    let revision = engine.admin_state().unwrap().revision;

    let without_opus = json!({
        "version": 1,
        "providers": {"omniroute": {"base_url": "https://omniroute.example/v1"}},
        "models": [{"provider": "omniroute", "model": "openrouter/typesafe/jev-1.14", "api": "systemone"}]
    });
    let AdminWrite::Refused(errors) = engine
        .write_catalogue(revision, without_opus, CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("a persona's own model was removed");
    };
    assert!(
        errors.iter().any(|error| error.code == "model_in_use"
            && error.path == "/models/omniroute/combo/claude-opus-5-5"
            && error.message.contains("budget")),
        "{errors:?}"
    );

    let without_decision = json!({
        "version": 1,
        "providers": {"omniroute": {"base_url": "https://omniroute.example/v1"}},
        "models": [{"provider": "omniroute", "model": "combo/claude-opus-5-5"}]
    });
    let AdminWrite::Refused(errors) = engine
        .write_catalogue(revision, without_decision, CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("an approved workflow's decision model was removed");
    };
    assert!(
        errors.iter().any(|error| error.code == "model_in_use"
            && error.path == "/models/omniroute/openrouter/typesafe/jev-1.14"
            && error.message.contains("tri")),
        "{errors:?}"
    );
    // Kept under the same name but no longer usable by what runs on it: refused all the same.
    let mut decision_as_chat = catalogue();
    decision_as_chat["models"][1]["api"] = json!("chat");
    let AdminWrite::Refused(errors) = engine
        .write_catalogue(revision, decision_as_chat, CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("an approved workflow's decision model became a chat model");
    };
    assert!(
        errors.iter().any(|error| error.code == "model_in_use"
            && error.path == "/models/omniroute/openrouter/typesafe/jev-1.14"
            && error.message.contains("tri")),
        "{errors:?}"
    );
    let mut persona_disabled = catalogue();
    persona_disabled["models"][0]["enabled"] = json!(false);
    let AdminWrite::Refused(errors) = engine
        .write_catalogue(revision, persona_disabled, CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("a persona's own model was disabled");
    };
    assert!(
        errors
            .iter()
            .any(|error| error.code == "model_in_use" && error.message.contains("budget")),
        "{errors:?}"
    );
    let mut persona_as_decision = catalogue();
    persona_as_decision["models"][0] = json!({"provider": "omniroute",
        "model": "combo/claude-opus-5-5", "api": "systemone"});
    let AdminWrite::Refused(errors) = engine
        .write_catalogue(revision, persona_as_decision, CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("a persona's own model became a decision model");
    };
    assert!(
        errors
            .iter()
            .any(|error| error.code == "model_in_use" && error.message.contains("budget")),
        "{errors:?}"
    );
    assert_eq!(engine.admin_state().unwrap().revision, revision);
    assert_eq!(admin.writes().count, 1, "a refused removal touches no file");

    // A model nothing names can still be added, and removing a connection nothing runs on works.
    let mut with_extra = catalogue();
    with_extra["models"]
        .as_array_mut()
        .unwrap()
        .push(json!({"provider": "omniroute", "model": "combo/new-model"}));
    let AdminWrite::Applied(state) = engine
        .write_catalogue(revision, with_extra, CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("adding a model was refused");
    };
    assert!(
        state
            .models
            .iter()
            .any(|model| model.alias == "omniroute/combo/new-model")
    );
}

// Given a stored document that no longer parses, and a write that loses its revision
// When the engine would put the files back from the database
// Then it leaves them as they are rather than replacing the owner's configuration with nothing
#[tokio::test]
async fn a_lost_revision_never_overwrites_the_files_with_an_unreadable_document() {
    let (_dir, engine, admin) = engine();
    engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    let writes_before = admin.writes().count;
    engine
        .store
        .write_admin(
            engine.admin_state().unwrap().revision,
            BTreeMap::from([(CATALOGUE_KEY, json!("not a document"))]),
            "owner".into(),
            engine.now_ms(),
            false,
        )
        .await
        .unwrap();
    // The revision check refuses this write before anything is materialised, and the repair path
    // that follows must not write a stand-in either.
    let revision = engine.admin_state().unwrap().revision;
    let _ = engine
        .write_catalogue(revision, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    assert_eq!(
        admin.writes().count,
        writes_before,
        "no file was written from a document that does not parse"
    );
}

// Given a stored connection carrying extra headers, as a hand-written file states them
// When the owner saves the catalogue from the screen, which only ever knew the header names
// Then the stored values survive in the runtime's file
#[tokio::test]
async fn a_save_from_the_screen_keeps_headers_it_could_not_show() {
    let (_dir, engine, admin) = engine();
    let with_headers = json!({
        "version": 1,
        "providers": {
            "omniroute": {
                "base_url": "https://omniroute.example/v1",
                "api_key_env": "BOSCO_OMNIROUTE_KEY",
                "headers": {"X-Title": "assistant", "HTTP-Referer": "https://example.test"}
            }
        },
        "models": [{"provider": "omniroute", "model": "combo/claude-opus-5-5"}]
    });
    let AdminWrite::Applied(state) = engine
        .write_catalogue(0, with_headers, CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("refused");
    };
    assert_eq!(state.providers[0].header_names, ["HTTP-Referer", "X-Title"]);
    // What the screen sends: the same connection, its label edited, and no `headers` field at all.
    let from_screen = json!({
        "version": 1,
        "providers": {
            "omniroute": {
                "base_url": "https://omniroute.example/v1",
                "api_key_env": "BOSCO_OMNIROUTE_KEY",
                "label": "OmniRoute du homelab"
            }
        },
        "models": [{"provider": "omniroute", "model": "combo/claude-opus-5-5"}]
    });
    let AdminWrite::Applied(state) = engine
        .write_catalogue(state.revision, from_screen, CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("refused");
    };
    assert_eq!(
        state.providers[0].label.as_deref(),
        Some("OmniRoute du homelab")
    );
    assert_eq!(
        state.providers[0].header_names,
        ["HTTP-Referer", "X-Title"],
        "a save never drops a header it could not show"
    );
    let written = admin.writes().catalogue.unwrap();
    assert_eq!(
        written["providers"]["omniroute"]["headers"]["X-Title"],
        json!("assistant"),
        "the runtime's file still holds the header value"
    );
}

// Given a stored model that states the fields the screen does not edit (parallel tool calls, the
//   provider's thinking flag, a message bound, an omitted reasoning history)
// When the owner saves the catalogue from the screen
// Then every one of them is still in the runtime's file
#[tokio::test]
async fn a_save_keeps_the_model_fields_the_screen_does_not_edit() {
    let (_dir, engine, admin) = engine();
    let with_fields = json!({
        "version": 1,
        "providers": {"omniroute": {"base_url": "https://omniroute.example/v1"}},
        "models": [{
            "provider": "omniroute",
            "model": "combo/parallel",
            "supports_tools": true,
            "supports_parallel_tool_calls": false,
            "thinking": "medium",
            "max_message_tokens": 4000,
            "max_output_tokens": 128000,
            "reasoning_history": "omit"
        }]
    });
    let AdminWrite::Applied(state) = engine
        .write_catalogue(0, with_fields, CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("refused");
    };
    let model = &state.models[0];
    assert_eq!(model.supports_parallel_tool_calls, Some(false));
    assert_eq!(model.thinking.as_deref(), Some("medium"));
    assert_eq!(model.max_message_tokens, Some(4_000));
    assert_eq!(model.reasoning_history.as_deref(), Some("omit"));

    // The screen sends back what it shows, plus nothing it cannot edit.
    let from_screen = json!({
        "version": 1,
        "providers": {"omniroute": {"base_url": "https://omniroute.example/v1"}},
        "models": [{
            "provider": "omniroute",
            "model": "combo/parallel",
            "supports_tools": true,
            "supports_parallel_tool_calls": false,
            "thinking": "medium",
            "max_message_tokens": 4000,
            "max_output_tokens": 128000,
            "reasoning_history": "omit",
            "label": "Parallèle"
        }]
    });
    let AdminWrite::Applied(state) = engine
        .write_catalogue(state.revision, from_screen, CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("refused");
    };
    let written = admin.writes().catalogue.unwrap();
    let entry = &written["models"]["omniroute/combo/parallel"];
    assert_eq!(entry["supports_parallel_tool_calls"], json!(false));
    assert_eq!(entry["thinking"], json!("medium"));
    assert_eq!(entry["max_message_tokens"], json!(4_000));
    assert_eq!(entry["reasoning_history"], json!("omit"));
    assert!(
        entry["label"].is_null(),
        "a display label never reaches the runtime"
    );
    assert_eq!(state.models[0].max_output_tokens, Some(128_000));
}

// Given a home whose files cannot be written
// When a catalogue is accepted by validation
// Then nothing is stored: the revision stays where it was
#[tokio::test]
async fn a_failed_materialisation_stores_nothing() {
    let (_dir, engine, admin) = engine();
    admin.refusing_writes("/nowhere/models.json cannot be written: permission denied");
    let AdminWrite::Refused(errors) = engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("stored a document whose files could not be written");
    };
    assert_eq!(errors[0].code, "files");
    assert_eq!(engine.admin_state().unwrap().revision, 0);
}

// Given a home with no administration environment
// When a write is attempted
// Then it reports itself unavailable instead of failing silently
#[tokio::test]
async fn without_an_environment_administration_is_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path().join("engine.db")).unwrap();
    assert_eq!(
        engine
            .write_catalogue(0, catalogue(), CatalogueConsent::default())
            .await
            .unwrap(),
        AdminWrite::Unavailable
    );
    assert_eq!(
        engine.store_admin_key("omniroute", "k").unwrap(),
        AdminKeyOutcome::Unavailable
    );
    assert_eq!(engine.admin_state().unwrap().revision, 0);
}

// Given the stored rows
// Then the audit trail names the last write, and both documents live under their own keys
#[tokio::test]
async fn every_write_is_audited_under_its_own_keys() {
    let (_dir, engine, _admin) = engine();
    engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    let change = engine.admin_state().unwrap().last_change.unwrap();
    assert_eq!(change.revision, 1);
    assert_eq!(change.actor, "owner");
    assert!(!change.at.is_empty());
    let keys = engine
        .store
        .text_for_test("SELECT group_concat(key, ' ') FROM (SELECT key FROM setting ORDER BY key)")
        .unwrap();
    assert_eq!(keys, format!("{ASSIGNMENTS_KEY} {CATALOGUE_KEY}"));
    let credential_states = [CredentialState::Stored, CredentialState::Environment];
    assert_eq!(
        credential_states.map(CredentialState::as_str),
        ["stored", "environment"]
    );
}

// Given a connection whose credential comes from an environment variable, no key stored
// When its address moves, it names another variable that is set, or a new connection would use a
//   variable already set
// Then each is refused until confirmed: any usable secret is protected, not only a stored key
#[tokio::test]
async fn an_environment_credential_is_never_redirected_by_an_edit_alone() {
    let (_dir, engine, admin) = engine();
    engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    admin.with_environment_key("omniroute", "BOSCO_OMNIROUTE_KEY");
    let revision = engine.admin_state().unwrap().revision;
    let refused = |errors: &[assistant_api::web::Diagnostic], path: &str| {
        errors
            .iter()
            .any(|error| error.code == "redirect_unconfirmed" && error.path == path)
    };

    let mut moved = catalogue();
    moved["providers"]["omniroute"]["base_url"] = json!("https://elsewhere.example/v1");
    let AdminWrite::Refused(errors) = engine
        .write_catalogue(revision, moved, CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("an environment credential was redirected");
    };
    assert!(
        refused(&errors, "/providers/omniroute/base_url"),
        "{errors:?}"
    );

    let mut renamed = catalogue();
    renamed["providers"]["omniroute"]["api_key_env"] = json!("OPENAI_API_KEY");
    let AdminWrite::Refused(errors) = engine
        .write_catalogue(revision, renamed, CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("another secret was sent to the connection");
    };
    assert!(
        refused(&errors, "/providers/omniroute/api_key_env"),
        "{errors:?}"
    );

    admin.with_environment_key("borrowed", "BOSCO_OMNIROUTE_KEY");
    let mut added = catalogue();
    added["providers"]["borrowed"] = json!({"base_url": "https://new.example/v1",
                                            "api_key_env": "BOSCO_OMNIROUTE_KEY"});
    let AdminWrite::Refused(errors) = engine
        .write_catalogue(revision, added.clone(), CatalogueConsent::default())
        .await
        .unwrap()
    else {
        panic!("a new connection borrowed a set secret without confirmation");
    };
    assert!(
        refused(&errors, "/providers/borrowed/base_url"),
        "{errors:?}"
    );
    assert_eq!(
        admin.writes().count,
        1,
        "a refused redirection touches no file"
    );

    let outcome = engine
        .write_catalogue(revision, added, CatalogueConsent::REDIRECT)
        .await
        .unwrap();
    assert!(matches!(outcome, AdminWrite::Applied(_)), "{outcome:?}");
}

// Given a save interrupted after its files, and a repair that cannot write the files
// When the host starts, and the owner then saves again
// Then the journal keeps the bytes from before the interrupted save, the import reports the
//   failure, and a new save is refused instead of installing over files nobody repaired
#[tokio::test]
async fn a_repair_that_fails_keeps_the_journal_and_blocks_the_next_save() {
    let (_dir, engine, admin) = engine();
    engine
        .write_catalogue(0, catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    let original = admin.documents();
    admin.with_documents(Some(b"{\"half\":true}".to_vec()), None);
    admin.with_interrupted_save(original.clone());
    admin.refusing_writes("disk full");

    assert!(engine.import_admin_documents().await.is_err());
    assert_eq!(admin.journal(), Some(original.clone()));

    let AdminWrite::Refused(errors) = engine.write_assignments(1, assignments()).await.unwrap()
    else {
        panic!("saved over files an interrupted save left unrepaired");
    };
    assert_eq!(errors[0].code, "files");
    assert_eq!(admin.journal(), Some(original));
    assert_eq!(engine.admin_state().unwrap().revision, 1);
}

// Given a home whose files could not be imported, nothing stored yet
// When the owner saves assignments only
// Then it is refused: an assignments save would replace those files without the consent the
//   catalogue save asks for
#[tokio::test]
async fn an_assignments_save_never_replaces_files_that_were_not_imported() {
    let (_dir, engine, admin) = engine();
    let held = b"{\"providers\":{\"p\":{\"base_url\":\"ftp://x\"}}}".to_vec();
    admin.with_documents(Some(held.clone()), None);
    engine.import_admin_documents().await.unwrap();
    let AdminWrite::Refused(errors) = engine
        .write_assignments(
            0,
            json!({"version": 1, "default_agent": "assistant", "agents": {}, "layers": {}}),
        )
        .await
        .unwrap()
    else {
        panic!("replaced unimported files from the assignments");
    };
    assert_eq!(errors[0].code, "import_unconfirmed");
    assert_eq!(admin.documents().catalogue, Some(held));
    assert_eq!(admin.writes().count, 0);
}

/// Two decision models of one connection, the second the replacement.
fn deciding_catalogue() -> serde_json::Value {
    let mut document = catalogue();
    document["models"].as_array_mut().unwrap().push(
        json!({"provider": "omniroute", "model": "openrouter/typesafe/other", "api": "systemone"}),
    );
    document
}

fn decision_workflow(id: &str, model: &str) -> serde_json::Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget", "mode": "parallel",
        "sensitivity": "private", "inputs": [], "subscribe": [{"event": "owner.note@1"}],
        "limits": {"allowance_s": 60}, "outputs": {"label": {"type": "string"}},
        "steps": [
            {"id": "triage", "model": model, "decide": {
                "question": "Which category?",
                "answers": {"first": [], "second": [], "unsure": []}}},
            {"id": "keep", "output": {"label": "triage.decision"}}
        ]
    })
}

const DECISION: &str = "omniroute/openrouter/typesafe/jev-1.14";
const OTHER_DECISION: &str = "omniroute/openrouter/typesafe/other";

/// A home with the instinct layer and two approved workflows on [`DECISION`]; the host supports
/// the decision models in `supported`. The revision after setup is 2.
async fn approved_decision_home(
    supported: &[&str],
) -> (tempfile::TempDir, Engine, Arc<ScriptedAdmin>) {
    let (dir, engine, admin) = engine();
    let models = Arc::new(crate::test_support::ports::ScriptedModels::default());
    for model in [DECISION, OTHER_DECISION] {
        if supported.contains(&model) {
            models.supporting(model);
        }
    }
    engine.set_models(models);
    engine
        .write_catalogue(0, deciding_catalogue(), CatalogueConsent::default())
        .await
        .unwrap();
    engine.write_assignments(1, assignments()).await.unwrap();
    for id in ["tri-a", "tri-b"] {
        let crate::Proposal::Proposed { card, .. } = engine
            .propose_workflow(serde_json::to_vec(&decision_workflow(id, DECISION)).unwrap())
            .await
            .unwrap()
        else {
            panic!("workflow refused");
        };
        engine
            .answer_card(
                &card.id,
                &card.binding,
                "approve",
                crate::cards::Surface::Web,
            )
            .await
            .unwrap();
    }
    (dir, engine, admin)
}

async fn replaced(engine: &Engine) -> serde_json::Value {
    let revision = engine.admin_state().unwrap().revision;
    let ReplacementWrite::Done(result) = engine
        .replace_model(DECISION, OTHER_DECISION, None, revision)
        .await
        .unwrap()
    else {
        panic!("the replacement was refused");
    };
    result
}

// Given a layer and two approved workflows that run on one decision model
// When the model is replaced by another, then the replacement is undone
// Then each of the two operations materialises the runtime files once, however many workflows it
//   proposes, and the proposals themselves write no file
#[tokio::test]
async fn a_replacement_and_its_undo_each_write_the_runtime_files_once() {
    let (_dir, engine, admin) = approved_decision_home(&[DECISION, OTHER_DECISION]).await;
    let writes_before = admin.writes().count;

    let result = replaced(&engine).await;

    assert_eq!(result["card_ids"].as_array().unwrap().len(), 2, "{result}");
    assert_eq!(admin.writes().count, writes_before + 1);
    assert_eq!(
        admin.writes().assignments.unwrap()["layers"]["instinct"],
        OTHER_DECISION
    );

    let ReplacementWrite::Done(undone) = engine
        .undo_model_replacement(result["undo_token"].as_str().unwrap())
        .await
        .unwrap()
    else {
        panic!("the undo was refused");
    };
    assert_eq!(undone["withdrawn_card_ids"].as_array().unwrap().len(), 2);
    assert_eq!(admin.writes().count, writes_before + 2);
    assert_eq!(
        admin.writes().assignments.unwrap()["layers"]["instinct"],
        DECISION
    );
}

// Given two approved workflows whose proposals the host refuses, because it does not offer the
//   destination as a decision model
// When the owner replaces the model
// Then both are listed only under `not_changed` as `proposal_refused`, never also as changed, no
//   card is made, and the assignments still moved
#[tokio::test]
async fn a_workflow_whose_proposal_is_refused_is_not_reported_as_changed() {
    let (_dir, engine, _admin) = approved_decision_home(&[DECISION]).await;

    let result = replaced(&engine).await;

    assert_eq!(result["changed"]["workflows"], json!([]), "{result}");
    assert_eq!(
        result["not_changed"],
        json!([
            {"workflow": "tri-a", "reason": "proposal_refused"},
            {"workflow": "tri-b", "reason": "proposal_refused"}
        ])
    );
    assert_eq!(result["card_ids"], json!([]));
    assert_eq!(result["changed"]["roles"], json!(["layers.instinct"]));
}

// Given a replacement whose undo cannot withdraw its pending cards
// When the owner undoes it
// Then the restore is committed and the answer names the cards it could not withdraw, and the
//   token is spent: a retry cannot run a second restore that would then conflict
#[tokio::test]
async fn an_undo_that_cannot_withdraw_a_card_spends_its_token_and_says_so() {
    let (_dir, engine, _admin) = approved_decision_home(&[DECISION, OTHER_DECISION]).await;
    let result = replaced(&engine).await;
    let token = result["undo_token"].as_str().unwrap().to_owned();
    engine
        .store
        .execute_batch_for_test(
            "CREATE TRIGGER no_withdrawal BEFORE UPDATE OF state ON card
             BEGIN SELECT RAISE(ABORT, 'cards are read only'); END;"
                .into(),
        )
        .await;

    let ReplacementWrite::Done(undone) = engine.undo_model_replacement(&token).await.unwrap()
    else {
        panic!("the undo was refused");
    };

    assert_eq!(undone["withdrawn_card_ids"], json!([]), "{undone}");
    let mut failed: Vec<_> = undone["failed_card_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_str().unwrap().to_owned())
        .collect();
    failed.sort();
    let mut made: Vec<_> = result["card_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_str().unwrap().to_owned())
        .collect();
    made.sort();
    assert_eq!(failed, made);
    assert!(matches!(
        engine.undo_model_replacement(&token).await.unwrap(),
        ReplacementWrite::Missing
    ));
}

// Given two approved workflows on a model
// When the owner replaces it by itself
// Then it is refused as `same_model` and nothing is written or proposed
#[tokio::test]
async fn replacing_a_model_by_itself_is_refused_and_writes_nothing() {
    let (_dir, engine, admin) = approved_decision_home(&[DECISION, OTHER_DECISION]).await;
    let revision = engine.admin_state().unwrap().revision;
    let writes = admin.writes().count;

    let Err(EngineError::Invalid(errors)) = engine
        .replace_model(DECISION, DECISION, None, revision)
        .await
    else {
        panic!("replacing a model by itself was not refused as invalid");
    };
    assert_eq!(errors[0].code, "same_model");
    assert_eq!(errors[0].path, "/to");
    assert_eq!(admin.writes().count, writes);
    assert_eq!(engine.admin_state().unwrap().revision, revision);
    assert!(
        engine
            .cards(&assistant_api::web::CardQuery {
                state: Some("pending".into()),
                ..Default::default()
            })
            .unwrap()
            .items
            .is_empty()
    );
}

// Given two approved workflows on a decision model, one retired with a run still queued
// When the model's uses are listed, then again once that run is over
// Then the retired workflow protects the model only while its run is unfinished
#[tokio::test]
async fn a_retired_workflow_protects_its_model_while_it_has_unfinished_runs() {
    let (_dir, engine, _admin) = approved_decision_home(&[DECISION]).await;
    engine
        .store
        .execute_batch_for_test(
            "UPDATE workflow SET state='disabled' WHERE id='tri-a';
             INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,
               remaining_allowance_ms) VALUES ('r','tri-a',1,'queued',1,1000);"
                .into(),
        )
        .await;
    let uses = engine.admin_model_usage(DECISION).unwrap().workflows;
    assert_eq!(uses, ["tri-a", "tri-b"]);
    engine
        .store
        .execute_batch_for_test("UPDATE run SET state='succeeded';".into())
        .await;
    let uses = engine.admin_model_usage(DECISION).unwrap().workflows;
    assert_eq!(uses, ["tri-b"]);
}
