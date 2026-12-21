//! Test-only card fixture: the real card schema and store operations in a child process that the
//! shared crash driver kills at a commit boundary.

use super::{Store, open_writer};
use crate::cards::{self, Answer, Answering, CardRules, NewCard, Subject, Surface};
use crate::test_support::{clock::ControlledClock, crash_points::park};
use assistant_core::time::{quiet::DEFAULT, zone::PARIS};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Card schema and its parents, one run and one proposed change.
pub(crate) fn seed(writer: &rusqlite::Connection) {
    for sql in [
        include_str!("migrations/event_workflow_run.sql"),
        include_str!("migrations/definition_grant_settings.sql"),
        include_str!("migrations/card.sql"),
        include_str!("migrations/definition_change_version.sql"),
        include_str!("migrations/card_withdrawal.sql"),
    ] {
        writer.execute_batch(sql).unwrap();
    }
    writer
        .execute_batch(
            "INSERT INTO definition_version VALUES ('workflow', 'wf', 1, 'fixture', '{}');
             INSERT INTO workflow (id, mode, state, active_version) VALUES ('wf', 'parallel', 'enabled', 1);
             INSERT INTO run (id, workflow_id, definition_version, state, admission_sequence, remaining_allowance_ms)
             VALUES ('run', 'wf', 1, 'waiting', 1, 180000);
             INSERT INTO definition_change (id, target_kind, target_id, base_version, proposed_version, proposed_hash)
             VALUES ('change', 'workflow', 'wf', NULL, 1, '0000000000000000000000000000000000000000000000000000000000000000');",
        )
        .unwrap();
}

/// 2026-12-09 10:00 in Paris (UTC+1), outside quiet hours.
pub(crate) fn morning() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_796_806_800)
}

pub(crate) fn step_card(id: &str, request: &str) -> NewCard {
    NewCard {
        id: id.into(),
        request_id: request.into(),
        subject: Subject::Step {
            run_id: "run".into(),
            node_id: "confirm".into(),
            iteration: 0,
        },
        request: serde_json::json!({"shown": "Pay EDF 82.00 EUR?"}),
        options: vec!["pay".into(), "later".into()],
        urgent: false,
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn rules() -> CardRules {
    CardRules {
        quiet: DEFAULT,
        zone: Arc::new(PARIS),
    }
}

/// Create the schema and one pending card, `card`, at 10:00 Paris time.
pub(crate) fn seed_card(path: &Path) {
    let writer = open_writer(path).unwrap();
    seed(&writer);
    let store = Store::start_writer(path.to_owned(), writer, 4).unwrap();
    let clock = ControlledClock::new(morning());
    runtime().block_on(async {
        let created = cards::create(&store, &clock, &rules(), step_card("card", "request")).await;
        assert!(matches!(created, Ok(cards::CreateOutcome::Created { .. })));
    });
    // The next stage opens the database in a child process: without closing, the writer thread
    // may still hold it and the child fails with « database is locked » (seen in CI, 2026-12-21).
    store.close();
}

/// One stage in a separate process. `answer-web*` approves on the web, `answer-telegram*` refuses
/// on Telegram, `withdraw*` withdraws the card as for a cancelled run and `apply*` claims the
/// application; `*-before` parks inside the writer transaction,
/// `*-after` parks once it committed, and the plain stage prints its outcome and exits.
pub(crate) fn child(path: &Path, stage: &str) {
    let mut writer = open_writer(path).unwrap();
    if stage.ends_with("-before") {
        writer
            .update_hook(Some(
                |action: rusqlite::hooks::Action, database: &str, table: &str, _: i64| {
                    if action == rusqlite::hooks::Action::SQLITE_UPDATE
                        && database == "main"
                        && table == "card"
                    {
                        park("CARD_BEFORE_COMMIT").unwrap();
                    }
                },
            ))
            .unwrap();
    }
    let store = Store::start_writer(path.to_owned(), writer, 4).unwrap();
    // `*-late` answers two hours after creation, past the one-hour deadline.
    let elapsed = if stage.contains("-late") { 7200 } else { 60 };
    let clock = ControlledClock::new(morning() + Duration::from_secs(elapsed));
    let binding = cards::binding(&step_card("card", "request")).unwrap();
    runtime().block_on(async {
        let outcome = if stage.starts_with("card-withdraw") {
            format!("{:?}", store.withdraw_card("card".into()).await.unwrap())
        } else if stage.starts_with("card-apply") {
            format!(
                "{:?}",
                store
                    .claim_card_application("card".into(), 1)
                    .await
                    .unwrap()
            )
        } else {
            let (answer, surface) = if stage.starts_with("card-answer-web") {
                (Answer::Option("pay".into()), Surface::Web)
            } else {
                (Answer::Refuse, Surface::Telegram)
            };
            let answering = Answering {
                card_id: "card".into(),
                binding,
                answer,
                surface,
            };
            format!(
                "{:?}",
                cards::answer(&store, Arc::new(clock), answering)
                    .await
                    .unwrap()
            )
        };
        if stage.ends_with("-after") {
            park("CARD_AFTER_COMMIT").unwrap();
        }
        println!("OUTCOME {outcome}");
    });
}

/// The card's state, answer, surface and whether it was applied, read after reopening.
pub(crate) fn snapshot(path: &Path) -> (String, Option<String>, Option<String>, bool) {
    let reader = open_writer(path).unwrap();
    reader
        .query_row(
            "SELECT state, answer, surface, applied_at IS NOT NULL FROM card WHERE id='card'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap()
}

/// A fully migrated engine.db with one approved event kind and one pending proposal of the new
/// workflow `matin`, proposed at 10:00 Paris time.
pub(crate) fn seed_proposal(path: &Path) {
    let store = Store::open(path).unwrap();
    let clock = Arc::new(ControlledClock::new(morning()));
    let definition = serde_json::json!({
        "lang": 1, "kind": "workflow", "id": "matin", "persona": "budget", "mode": "parallel",
        "sensitivity": "private", "inputs": [], "subscribe": [{"event": "demo.reading@1"}],
        "limits": {"allowance_s": 60}, "outputs": {"morning": {"type": "boolean"}},
        "steps": [{"id": "morning_check", "output": {"morning": "dates.hour(now) < 12"}}]
    });
    runtime().block_on(async {
        store
            .write(|tx| {
                tx.execute_batch(
                    "INSERT INTO definition_version VALUES ('event_kind','demo.reading',1,'kind','{}');",
                )
            })
            .await
            .unwrap();
        let proposed = store
            .propose_workflow(
                serde_json::to_vec(&definition).unwrap(),
                super::definitions::ProposalIds {
                    change_id: "change".into(),
                    card_id: "card".into(),
                },
                clock,
                rules(),
                super::definitions::Host {
                    personas: vec!["budget".into()],
                    tools: None,
                    agents: None,
                    models: None,
                    transforms: None,
                    decision_model: assistant_core::definitions::DEFAULT_DECISION_MODEL.into(),
                },
                None,
            )
            .await
            .unwrap();
        assert!(matches!(
            proposed,
            super::definitions::Proposed::Card { version: 1, .. }
        ));
    });
    store.close();
}

/// `proposal-approve*` approves the proposal on the web; `*-before` parks inside the writer
/// transaction once the card row is updated, `*-after` once it committed.
pub(crate) fn proposal_child(path: &Path, stage: &str) {
    let mut writer = open_writer(path).unwrap();
    let binding: String = writer
        .query_row("SELECT binding FROM card WHERE id='card'", [], |r| r.get(0))
        .unwrap();
    if stage.ends_with("-before") {
        writer
            .update_hook(Some(
                |action: rusqlite::hooks::Action, database: &str, table: &str, _: i64| {
                    if action == rusqlite::hooks::Action::SQLITE_INSERT
                        && database == "main"
                        && table == "workflow"
                    {
                        park("CARD_BEFORE_COMMIT").unwrap();
                    }
                },
            ))
            .unwrap();
    }
    let store = Store::start_writer(path.to_owned(), writer, 4).unwrap();
    let clock = Arc::new(ControlledClock::new(morning() + Duration::from_secs(60)));
    runtime().block_on(async {
        let answering = Answering {
            card_id: "card".into(),
            binding,
            answer: Answer::Option(cards::APPROVE.into()),
            surface: Surface::Web,
        };
        let outcome = store
            .answer_activating(
                answering,
                clock,
                super::definitions::Host {
                    personas: vec!["budget".into()],
                    tools: None,
                    agents: None,
                    models: None,
                    transforms: None,
                    decision_model: assistant_core::definitions::DEFAULT_DECISION_MODEL.into(),
                },
            )
            .await
            .unwrap()
            .answered;
        if stage.ends_with("-after") {
            park("CARD_AFTER_COMMIT").unwrap();
        }
        println!("OUTCOME {outcome:?}");
    });
}

/// The card's state, whether it was applied, and how many workflows and subscriptions exist.
pub(crate) fn proposal_snapshot(path: &Path) -> (String, bool, i64, i64) {
    let reader = open_writer(path).unwrap();
    reader
        .query_row(
            "SELECT state, applied_at IS NOT NULL, (SELECT COUNT(*) FROM workflow),
                    (SELECT COUNT(*) FROM subscription)
             FROM card WHERE id='card'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap()
}
