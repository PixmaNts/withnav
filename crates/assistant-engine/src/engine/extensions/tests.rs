use std::sync::Mutex;

use assistant_api::extension::Evidence;
use assistant_core::extension::{Files, ToolPin, Tools};

use super::*;
use crate::extensions::{APPROVE, APPROVE_ERASE, APPROVE_TRIED};
use crate::ports::extensions::{Approval, Prepared, PreparedFuture};
use crate::test_support::clock::ControlledClock;

/// A host whose data is a list of what was done to it.
#[derive(Default)]
struct Data {
    done: Arc<Mutex<Vec<String>>>,
    refuses: Mutex<Option<String>>,
}

struct Ready(Arc<Mutex<Vec<String>>>, String);

impl Prepared for Ready {
    fn commit(self: Box<Self>) {
        self.0.lock().unwrap().push(self.1);
    }
}

impl ExtensionHost for Data {
    fn prepare(&self, approval: Approval) -> PreparedFuture<'_> {
        Box::pin(async move {
            if let Some(why) = self.refuses.lock().unwrap().clone() {
                return Err(why);
            }
            let files = approval.files.map_or(0, |files| files.len());
            let said = format!(
                "{}@{} {} {files} {}",
                approval.id,
                approval.version,
                approval.option,
                approval.trial.unwrap_or_default()
            );
            Ok(Box::new(Ready(Arc::clone(&self.done), said)) as Box<dyn Prepared>)
        })
    }
}

fn open() -> (tempfile::TempDir, Engine, Arc<Data>) {
    let dir = tempfile::tempdir().unwrap();
    let clock =
        ControlledClock::new(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_796_806_800));
    let engine = Engine::open_with_clock(dir.path().join("e.db"), Arc::new(clock)).unwrap();
    let data = Arc::new(Data::default());
    engine.set_extensions(Arc::clone(&data) as Arc<dyn ExtensionHost>);
    (dir, engine, data)
}

fn version(program: &str) -> NewExtension {
    NewExtension {
        id: "budget".into(),
        title: "Budget".into(),
        files: Some(Files::from([
            ("extension.toml".into(), "id = \"budget\"".into()),
            ("main.py".into(), program.into()),
        ])),
        tools: Tools::from([(
            "banque__soldes".into(),
            ToolPin {
                declaration: "d1".into(),
                acts: false,
            },
        )]),
        trial: Some("t1".into()),
        sentence: "Suit vos dépenses.".into(),
        evidence: Evidence {
            tests: vec!["Deux relevés".into()],
            ..Evidence::default()
        },
        options: vec![APPROVE_TRIED.into(), APPROVE.into()],
        aside: None,
        conversation: Some("c1".into()),
    }
}

async fn propose(engine: &Engine, new: NewExtension) -> String {
    engine.propose_extension(new).await.unwrap().0
}

async fn accept(engine: &Engine, proposal: &str, choice: &str) -> Result<(), String> {
    let accepted = engine.accept_extension(proposal, choice, None);
    accepted.await.unwrap()
}

// Given a proposed extension
// When it is read, then accepted with one of its choices
// Then nothing was in service before, the proposal names it, the exact files shown are then in
//   service, and the host's data followed that choice
#[tokio::test]
async fn an_approval_puts_exactly_the_shown_version_in_service() {
    let (_dir, engine, data) = open();
    let id = propose(&engine, version("un")).await;
    let kept = engine.proposal(&id).unwrap().unwrap();
    assert_eq!(
        (
            kept.kind.as_str(),
            kept.target.as_deref(),
            kept.summary.as_str()
        ),
        ("app", Some("budget"), "Nouvelle extension « Budget »")
    );
    assert!(!kept.content.contains("\"un\""), "{}", kept.content);
    assert_eq!(engine.active_extension("budget").unwrap(), None);
    let known = engine.known_extensions().unwrap();
    assert_eq!(
        (known[0].version, known[0].proposal.as_deref()),
        (None, Some(id.as_str()))
    );

    let shown = engine.proposed_extension(&id).unwrap().unwrap();
    assert_eq!(shown.options, [APPROVE_TRIED, APPROVE]);
    assert_eq!(shown.evidence.tests, ["Deux relevés"]);
    assert_eq!(shown.files.unwrap()["main.py"], "un");

    assert_eq!(accept(&engine, &id, APPROVE_TRIED).await, Ok(()));
    let active = engine.active_extension("budget").unwrap().unwrap();
    assert_eq!(
        (active.version, active.files["main.py"].as_str()),
        (1, "un")
    );
    // What was approved of its tools comes back with it, and under the same hash.
    assert_eq!(active.tools["banque__soldes"].declaration, "d1");
    assert_eq!(engine.proposal(&id).unwrap().unwrap().state, "accepted");
    let mut other = version("un");
    other.tools.get_mut("banque__soldes").unwrap().declaration = "d2".into();
    let again = propose(&engine, other).await;
    let again = engine.proposed_extension(&again).unwrap().unwrap();
    assert_ne!(again.hash, active.hash);
    assert_eq!(
        engine.active_extension("budget").unwrap().unwrap().version,
        1
    );
    assert_eq!(*data.done.lock().unwrap(), ["budget@1 approve_tried 2 t1"]);
    assert!(accept(&engine, &id, APPROVE).await.is_err());
    assert_eq!(data.done.lock().unwrap().len(), 1);
}

// Given an extension in service and a second version proposed, then a third
// When the owner answers the replaced proposal, then refuses the newest
// Then the version in service never changed and the history says what became of each
#[tokio::test]
async fn a_refused_or_replaced_proposal_changes_nothing() {
    let (_dir, engine, data) = open();
    let id = propose(&engine, version("un")).await;
    accept(&engine, &id, APPROVE).await.unwrap();
    let second = propose(&engine, version("deux")).await;
    let third = propose(&engine, version("trois")).await;
    assert!(accept(&engine, &second, APPROVE).await.is_err());
    let shown = engine.proposed_extension(&third).unwrap().unwrap();
    assert_eq!(shown.old.unwrap()["main.py"], "un");
    assert_eq!(shown.base, Some(1));
    engine.settle_proposal(&third, "refused").await.unwrap();
    assert!(accept(&engine, &third, APPROVE).await.is_err());
    assert_eq!(
        engine.active_extension("budget").unwrap().unwrap().version,
        1
    );
    assert_eq!(data.done.lock().unwrap().len(), 1);
    let states: Vec<_> = engine
        .extension_versions("budget")
        .unwrap()
        .into_iter()
        .map(|v| (v.version, v.state, v.active))
        .collect();
    assert_eq!(
        states,
        [
            (3, "refused".to_owned(), false),
            (2, "replaced".to_owned(), false),
            (1, "accepted".to_owned(), true)
        ]
    );
}

// Given data that cannot take the new version
// When the owner accepts it
// Then he is told why, nothing is in service and the proposal still waits for him, however long
#[tokio::test]
async fn data_that_cannot_follow_stops_the_approval() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(ControlledClock::new(
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_796_806_800),
    ));
    let engine = Engine::open_with_clock(dir.path().join("e.db"), Arc::clone(&clock) as _).unwrap();
    let data = Arc::new(Data::default());
    engine.set_extensions(Arc::clone(&data) as Arc<dyn ExtensionHost>);
    *data.refuses.lock().unwrap() = Some("L’étape 2 échoue sur vos données.".into());
    let id = propose(&engine, version("un")).await;
    let why = accept(&engine, &id, APPROVE).await.unwrap_err();
    assert!(why.contains("étape 2"), "{why}");
    assert_eq!(engine.active_extension("budget").unwrap(), None);
    *data.refuses.lock().unwrap() = None;
    clock.advance(std::time::Duration::from_secs(8 * 24 * 60 * 60));
    assert_eq!(accept(&engine, &id, APPROVE).await, Ok(()));
}

// Given an extension in service, suspended with a reason
// When it is trusted again, then its removal is proposed and approved
// Then the reason is read while it lasts, the removal goes through a proposal too, nothing of it
//   is in service after, and a new proposal of the same name starts from nothing
#[tokio::test]
async fn an_extension_is_suspended_restored_and_removed() {
    let (_dir, engine, data) = open();
    let id = propose(&engine, version("un")).await;
    accept(&engine, &id, APPROVE).await.unwrap();
    assert!(
        !engine
            .suspend_extension("budget", 7, "autre")
            .await
            .unwrap()
    );
    assert!(
        engine
            .suspend_extension("budget", 1, "Ses données sont illisibles.")
            .await
            .unwrap()
    );
    let known = engine.known_extensions().unwrap();
    assert!(known[0].suspended);
    assert_eq!(
        known[0].reason.as_deref(),
        Some("Ses données sont illisibles.")
    );
    assert!(engine.trust_extension("budget", 1, "0.13.0").await.unwrap());
    let known = engine.known_extensions().unwrap();
    assert_eq!(
        (known[0].suspended, known[0].checked_with.as_deref()),
        (false, Some("0.13.0"))
    );

    let gone = NewExtension {
        files: None,
        tools: Tools::new(),
        trial: None,
        sentence: "Retire le budget.".into(),
        options: vec![APPROVE.into(), APPROVE_ERASE.into()],
        ..version("")
    };
    let id = propose(&engine, gone).await;
    accept(&engine, &id, APPROVE_ERASE).await.unwrap();
    assert_eq!(data.done.lock().unwrap()[1], "budget@2 approve_erase 0 ");
    assert_eq!(engine.active_extension("budget").unwrap(), None);
    assert!(engine.known_extensions().unwrap().is_empty());
    let removed = engine.removed_extensions().unwrap();
    assert_eq!(removed, [("budget".to_owned(), true)]);
    let id = propose(&engine, version("un")).await;
    assert_eq!(engine.proposed_extension(&id).unwrap().unwrap().base, None);
}

// Given a question about a send
// When the same content is pressed again, when it is settled, when a day passes, and when another
//   version is approved
// Then one question waits for one content, a day at most, and a new version ends it
#[tokio::test]
async fn a_question_waits_a_day_for_one_answer() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(ControlledClock::new(
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_796_806_800),
    ));
    let engine = Engine::open_with_clock(dir.path().join("e.db"), Arc::clone(&clock) as _).unwrap();
    engine.set_extensions(Arc::new(Data::default()) as Arc<dyn ExtensionHost>);
    let ask = async |id: &str, what: &str| {
        let question = crate::extensions::KeptQuestion {
            expires_at: String::new(),
            id: id.into(),
            extension: "budget".into(),
            call: id.into(),
            what: what.into(),
            press: "{}".into(),
            waits: true,
        };
        engine.keep_extension_question(question).await.unwrap();
    };
    let open = || {
        let open = engine.extension_questions().unwrap().into_iter();
        open.filter(|q| q.waits).map(|q| q.id).collect::<Vec<_>>()
    };
    ask("q1", "a").await;
    ask("q2", "a").await;
    assert_eq!(open(), ["q2"], "one question for one content");
    engine.settle_extension_question("q2").await.unwrap();
    assert!(open().is_empty());

    ask("q3", "b").await;
    let id = propose(&engine, version("un")).await;
    assert_eq!(open(), ["q3"], "a proposal ends nothing");
    accept(&engine, &id, APPROVE).await.unwrap();
    assert!(open().is_empty());

    ask("q4", "c").await;
    clock.advance(std::time::Duration::from_secs(24 * 60 * 60));
    assert!(open().is_empty());
}
