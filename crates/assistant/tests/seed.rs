use assistant::domain::{DecisionStatus, DomainStore, SuggestionStatus};
use assistant::seed::{Dataset, seed};
use assistant::{AssistantDirs, settings, store};

const NOW: i64 = 1_796_198_400_000;

#[test]
fn demo_populates_coherent_isolated_domain_data() {
    let root = tempfile::tempdir().unwrap();
    let dirs = AssistantDirs::under(&root.path().join("fixture")).unwrap();
    seed(&dirs, Dataset::Demo, NOW).unwrap();
    let settings = settings::Settings::load(&dirs).unwrap();
    assert_eq!(settings.mailbox_dir, dirs.data_dir.join("fixture-mailbox"));
    assert!(
        assistant::mailbox::read_after(&settings.mailbox_dir, None)
            .unwrap()
            .is_empty()
    );
    assert!(!dirs.models_path().exists());
    assert!(!dirs.config_dir.join("auth.json").exists());
    let store = DomainStore::open(&dirs.work_db()).unwrap();
    assert_eq!(
        store
            .personas()
            .unwrap()
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["Coordinator", "Budget", "Ops", "Shopper"]
    );
    let today = store.today(NOW).unwrap();
    assert_eq!(today.needs_you.len(), 1);
    assert_eq!(today.team.len(), 2);
    assert_eq!(today.done_recently.len(), 1);
    assert_eq!(today.decisions.len(), 2);
    assert!(
        today
            .decisions
            .iter()
            .all(|d| d.status == DecisionStatus::Pending && !d.evidence_refs.is_empty())
    );
    assert_eq!(today.suggestions.len(), 1);
    assert_eq!(today.suggestions[0].status, SuggestionStatus::Active);
    assert!(today.suggestions[0].expires_at > NOW);
    assert_eq!(store.item("watch").unwrap().unwrap().status, "watching");
    assert_eq!(store.detail("bill").unwrap().evidence.len(), 1);
    assert!(store.item("bill").unwrap().unwrap().facts["amount"].is_number());
    assert_eq!(store.workflow_versions("bill-workflow").unwrap().len(), 1);
    assert_eq!(store.runs("bill-workflow").unwrap().len(), 1);
    assert!(today.activities.iter().any(|a| a.routine));
    let unchecked = today
        .health
        .iter()
        .find(|h| h.status == "unchecked")
        .unwrap();
    assert!(unchecked.last_ok_at.is_some());
    assert_ne!(unchecked.last_ok_at.as_ref(), Some(&unchecked.checked_at));
    assert!(today.health.iter().any(|h| h.status == "ok"));
    assert!(
        store::WorkStore::open(&dirs.work_db())
            .unwrap()
            .pending()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn empty_and_worst_case_datasets() {
    for dataset in [Dataset::Empty, Dataset::WorstCase] {
        let root = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(&root.path().join("fixture")).unwrap();
        seed(&dirs, dataset, NOW).unwrap();
        let store = DomainStore::open(&dirs.work_db()).unwrap();
        if dataset == Dataset::Empty {
            assert!(store.personas().unwrap().is_empty());
            assert_eq!(store.counts().unwrap().all, 0);
            assert!(store.health().unwrap().is_empty());
            assert!(store.after(0).unwrap().is_empty());
        } else {
            assert!(store.detail("bill").unwrap().evidence[0].reference.len() > 80);
            assert!(store.item("incident").unwrap().unwrap().next_actor.len() > 60);
            assert_eq!(store.today(NOW).unwrap().suggestions.len(), 1);
            assert!(
                store
                    .today(NOW + 3 * 86_400_000)
                    .unwrap()
                    .suggestions
                    .is_empty()
            );
        }
    }
}

#[test]
fn refuses_existing_data_config_and_partial_home_without_overwriting() {
    for existing in [
        "data/work.db",
        "config/assistant.json",
        "data/fixture-mailbox/mail.json",
        "other",
    ] {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("fixture");
        let path = home.join(existing);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"preserve").unwrap();
        let dirs = AssistantDirs::under(&home).unwrap();
        assert!(seed(&dirs, Dataset::Demo, NOW).is_err(), "{existing}");
        assert_eq!(std::fs::read(path).unwrap(), b"preserve");
    }
    let root = tempfile::tempdir().unwrap();
    let dirs = AssistantDirs::under(&root.path().join("fixture")).unwrap();
    seed(&dirs, Dataset::Empty, NOW).unwrap();
    let config = std::fs::read(dirs.config_dir.join(settings::FILE)).unwrap();
    assert!(seed(&dirs, Dataset::Demo, NOW).is_err());
    assert_eq!(
        std::fs::read(dirs.config_dir.join(settings::FILE)).unwrap(),
        config
    );
    assert!(
        DomainStore::open(&dirs.work_db())
            .unwrap()
            .items()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn seed_cli_requires_a_fresh_explicit_home() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("demo");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_assistant"))
        .args(["--home", home.to_str().unwrap(), "seed", "demo"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let state = DomainStore::open(&home.join("data/work.db")).unwrap();
    assert_eq!(state.items().unwrap().len(), 4);
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_assistant"))
        .args(["--home", home.to_str().unwrap(), "seed", "empty"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(state.items().unwrap().len(), 4);
}
