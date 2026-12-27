use std::sync::Mutex;

use assistant_api::extension::Evidence;
use assistant_core::extension::{Files, ToolPin, Tools};

use super::*;
use crate::CardAnswered;
use crate::cards::{APPROVE, REFUSE, Surface};
use crate::extensions::{APPROVE_ERASE, APPROVE_TRIED};
use crate::ports::extensions::{Approval, PreparedFuture};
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
        prepared_on: None,
        conversation: Some("c1".into()),
    }
}

async fn propose(engine: &Engine, new: NewExtension) -> assistant_api::web::CardItem {
    match engine.propose_extension(new).await.unwrap() {
        Proposal::Proposed { card, .. } => *card,
        other => panic!("{other:?}"),
    }
}

async fn answer(
    engine: &Engine,
    card: &assistant_api::web::CardItem,
    option: &str,
) -> CardAnswered {
    engine
        .answer_card(&card.id, &card.binding, option, Surface::Telegram)
        .await
        .unwrap()
}

// Given a proposed extension
// When its card is read, then approved with one of its options from Telegram
// Then nothing was in service before, the card says what it does in one sentence and carries no
//   file, the exact files shown are then in service, and the host's data followed that choice
#[tokio::test]
async fn an_approval_puts_exactly_the_shown_version_in_service() {
    let (_dir, engine, data) = open();
    let card = propose(&engine, version("un")).await;
    let change = card.change.as_ref().expect("a change is shown");
    assert_eq!(
        (
            change.target_kind.as_str(),
            change.target_id.as_str(),
            change.version
        ),
        ("extension", "budget", 1)
    );
    assert!(
        change.sentence.contains("Suit vos dépenses."),
        "{}",
        change.sentence
    );
    assert!(!change.definition.contains("un\""), "{}", change.definition);
    assert_eq!(card.options, [APPROVE_TRIED, APPROVE]);
    assert_eq!(engine.active_extension("budget").unwrap(), None);
    let known = engine.known_extensions().unwrap();
    assert_eq!(
        (known[0].version, known[0].card_id.as_deref()),
        (None, Some(card.id.as_str()))
    );

    let shown = engine.proposed_extension(&card.id).unwrap().unwrap();
    assert_eq!(shown.evidence.tests, ["Deux relevés"]);
    assert_eq!(shown.files.unwrap()["main.py"], "un");

    let answered = answer(&engine, &card, APPROVE_TRIED).await;
    assert!(
        matches!(answered, CardAnswered::Answered(_)),
        "{answered:?}"
    );
    let active = engine.active_extension("budget").unwrap().unwrap();
    assert_eq!(
        (active.version, active.files["main.py"].as_str()),
        (1, "un")
    );
    // What was approved of its tools comes back with it, and under the same hash.
    assert_eq!(active.tools["banque__soldes"].declaration, "d1");
    let mut other = version("un");
    other.tools.get_mut("banque__soldes").unwrap().declaration = "d2".into();
    let again = propose(&engine, other).await;
    assert_ne!(again.change.unwrap().proposed_hash, active.hash);
    assert_eq!(engine.approved_extension("budget").unwrap(), Some(1));
    assert_eq!(*data.done.lock().unwrap(), ["budget@1 approve_tried 2 t1"]);
    let again = answer(&engine, &card, APPROVE).await;
    assert!(matches!(again, CardAnswered::NotPending(_)), "{again:?}");
    assert_eq!(data.done.lock().unwrap().len(), 1);
}

// Given an extension in service and a second version proposed, then a third
// When the owner answers the replaced card, then refuses the newest
// Then the version in service never changed and the history says what became of each
#[tokio::test]
async fn a_refused_or_replaced_card_changes_nothing() {
    let (_dir, engine, data) = open();
    let card = propose(&engine, version("un")).await;
    answer(&engine, &card, APPROVE).await;
    let second = propose(&engine, version("deux")).await;
    let third = propose(&engine, version("trois")).await;
    let answered = answer(&engine, &second, APPROVE).await;
    assert!(
        matches!(answered, CardAnswered::Withdrawn(_)),
        "{answered:?}"
    );
    let shown = engine.proposed_extension(&third.id).unwrap().unwrap();
    assert_eq!(shown.old.unwrap()["main.py"], "un");
    assert_eq!(shown.base, Some(1));
    let answered = answer(&engine, &third, REFUSE).await;
    assert!(
        matches!(answered, CardAnswered::Answered(_)),
        "{answered:?}"
    );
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
            (2, "withdrawn".to_owned(), false),
            (1, "approved".to_owned(), true)
        ]
    );
}

// Given data that cannot take the new version
// When the owner approves it
// Then he is told why, nothing is in service and the card still waits for him
#[tokio::test]
async fn data_that_cannot_follow_stops_the_approval() {
    let (_dir, engine, data) = open();
    *data.refuses.lock().unwrap() = Some("L’étape 2 échoue sur vos données.".into());
    let card = propose(&engine, version("un")).await;
    match answer(&engine, &card, APPROVE).await {
        CardAnswered::Rejected(why) => assert!(why[0].message.contains("étape 2"), "{why:?}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(engine.active_extension("budget").unwrap(), None);
    *data.refuses.lock().unwrap() = None;
    let answered = answer(&engine, &card, APPROVE).await;
    assert!(
        matches!(answered, CardAnswered::Answered(_)),
        "{answered:?}"
    );
}

// Given an extension in service, suspended with a reason
// When it is trusted again, then its removal is proposed and approved
// Then the reason is read while it lasts, the removal goes through the same card, nothing of it is
//   in service after, and a new proposal of the same name starts from nothing
#[tokio::test]
async fn an_extension_is_suspended_restored_and_removed() {
    let (_dir, engine, data) = open();
    let card = propose(&engine, version("un")).await;
    answer(&engine, &card, APPROVE).await;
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
    let card = propose(&engine, gone).await;
    answer(&engine, &card, APPROVE_ERASE).await;
    assert_eq!(data.done.lock().unwrap()[1], "budget@2 approve_erase 0 ");
    assert_eq!(engine.active_extension("budget").unwrap(), None);
    assert_eq!(engine.approved_extension("budget").unwrap(), Some(2));
    assert!(engine.known_extensions().unwrap().is_empty());
    let card = propose(&engine, version("un")).await;
    assert_eq!(card.change.unwrap().base_version, None);
}

// Given a question about a send
// When a day passes, when it is answered twice, and when another version is approved
// Then it waits a day at most, the first answer alone finds it waiting, and a new version ends it
#[tokio::test]
async fn a_question_waits_a_day_for_one_answer() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(ControlledClock::new(
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_796_806_800),
    ));
    let engine = Engine::open_with_clock(dir.path().join("e.db"), Arc::clone(&clock) as _).unwrap();
    engine.set_extensions(Arc::new(Data::default()) as Arc<dyn ExtensionHost>);
    let ask = async |id: &str, call: &str| {
        let question = crate::extensions::KeptQuestion {
            id: id.into(),
            extension: "budget".into(),
            call: call.into(),
            press: "{}".into(),
        };
        engine.keep_extension_question(question).await.unwrap();
    };
    let open = || {
        let open = engine.extension_questions().unwrap();
        open.into_iter().map(|q| q.id).collect::<Vec<_>>()
    };
    ask("q1", "a").await;
    ask("q2", "a").await;
    assert_eq!(open(), ["q2"], "one question for a press");
    assert!(engine.settle_extension_question("q2").await.unwrap());
    assert!(!engine.settle_extension_question("q2").await.unwrap());
    assert!(engine.extension_question("q2").unwrap().is_some());

    ask("q3", "b").await;
    let card = propose(&engine, version("un")).await;
    assert_eq!(open(), ["q3"], "a proposal ends nothing");
    answer(&engine, &card, APPROVE).await;
    assert!(open().is_empty());

    ask("q4", "c").await;
    clock.advance(std::time::Duration::from_secs(24 * 60 * 60));
    assert!(open().is_empty());
    assert!(!engine.settle_extension_question("q4").await.unwrap());
}
