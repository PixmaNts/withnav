use super::*;
use crate::Engine;
use crate::cards::{self, Surface};
use crate::test_support::clock::ControlledClock;
use assistant_api::web::{CardQuery, WorkflowQuery};
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 2026-12-09 10:00 in Paris (UTC+1), outside quiet hours: a card expires one hour later.
fn morning() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_796_806_800)
}

const HOUR: Duration = Duration::from_secs(3600);

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

struct Home {
    _dir: tempfile::TempDir,
    engine: Engine,
    clock: ControlledClock,
    rt: tokio::runtime::Runtime,
}

/// An engine with one approved event kind, `demo.reading@1`.
fn home() -> Home {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine =
        Engine::open_with_clock(dir.path().join("engine.db"), Arc::new(clock.clone())).unwrap();
    engine.set_personas(["coordinator", "budget"]);
    let rt = runtime();
    rt.block_on(engine.store.execute_batch_for_test(
        "INSERT INTO definition_version VALUES ('event_kind','demo.reading',1,'kind','{}');".into(),
    ));
    Home {
        _dir: dir,
        engine,
        clock,
        rt,
    }
}

fn definition(id: &str, expression: &str) -> serde_json::Value {
    json!({
        "lang": 1,
        "kind": "workflow",
        "id": id,
        "persona": "budget",
        "mode": "parallel",
        "sensitivity": "private",
        "inputs": [],
        "subscribe": [{"event": "demo.reading@1"}],
        "limits": {"allowance_s": 60},
        "outputs": {"morning": {"type": "boolean"}},
        "steps": [{"id": "morning_check", "output": {"morning": expression}}]
    })
}

fn bytes(value: &serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

impl Home {
    fn propose(&self, bytes: Vec<u8>) -> Proposal {
        self.rt
            .block_on(self.engine.propose_workflow(bytes))
            .unwrap()
    }

    fn proposed(&self, bytes: Vec<u8>) -> (CardItem, u64, bool) {
        match self.propose(bytes) {
            Proposal::Proposed {
                card,
                version,
                reused,
            } => (*card, version, reused),
            Proposal::Invalid(errors) => panic!("refused: {errors:?}"),
        }
    }

    fn answer(&self, card: &CardItem, option: &str) -> CardAnswered {
        self.rt
            .block_on(
                self.engine
                    .answer_card(&card.id, &card.binding, option, Surface::Web),
            )
            .unwrap()
    }

    fn count(&self, sql: &'static str) -> i64 {
        self.engine
            .store
            .text_for_test(sql)
            .unwrap()
            .parse()
            .unwrap()
    }

    /// Versions, changes, cards, workflows, subscriptions.
    fn rows(&self) -> [i64; 5] {
        [
            self.count("SELECT CAST(COUNT(*) AS TEXT) FROM definition_version WHERE target_kind='workflow'"),
            self.count("SELECT CAST(COUNT(*) AS TEXT) FROM definition_change"),
            self.count("SELECT CAST(COUNT(*) AS TEXT) FROM card"),
            self.count("SELECT CAST(COUNT(*) AS TEXT) FROM workflow"),
            self.count("SELECT CAST(COUNT(*) AS TEXT) FROM subscription"),
        ]
    }

    fn card(&self, id: &str) -> CardItem {
        self.engine.card(id).unwrap().unwrap()
    }

    fn applied(&self, id: &str) -> bool {
        let sql = format!("SELECT CAST(applied_at IS NOT NULL AS TEXT) FROM card WHERE id='{id}'");
        let sql: &'static str = Box::leak(sql.into_boxed_str());
        self.count(sql) == 1
    }
}

fn codes(proposal: Proposal) -> Vec<(String, String)> {
    match proposal {
        Proposal::Invalid(errors) => errors.into_iter().map(|d| (d.code, d.path)).collect(),
        other => panic!("accepted: {other:?}"),
    }
}

// Given definitions that do not parse, ask for rights, use an unsupported step, read the event
//   or reuse an existing workflow id
// When each is proposed
// Then each is refused with its diagnostic and nothing is stored
#[test]
fn an_invalid_proposal_stores_nothing() {
    let home = home();
    let mut asks_rights = definition("w", "dates.hour(now) < 12");
    asks_rights["inputs"] = json!(["mail"]);
    let mut twice = definition("w", "dates.hour(now) < 12");
    twice["subscribe"] = json!([{"event": "demo.reading@1"}, {"event": "demo.reading@1"}]);
    let mut unsupported = definition("w", "dates.hour(now) < 12");
    unsupported["steps"] =
        json!([{"id": "a", "find_tasks": {"where": "True", "none": [], "one": [], "several": []}}]);
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (
            b"{\"lang\":1,\"kind\":\"workflow\",\"id\":\"a\",\"id\":\"b\"}".to_vec(),
            "parse",
        ),
        (b"not json".to_vec(), "parse"),
        (bytes(&asks_rights), "unsupported_rights_delta"),
        (bytes(&twice), "duplicate_subscription"),
        (bytes(&unsupported), "unregistered_executor"),
        (
            bytes(&definition("w", "event.payload.kwh > 1")),
            "event_schema_unavailable",
        ),
        (
            bytes(&json!({"lang": 1, "kind": "persona", "id": "p"})),
            "unsupported_kind",
        ),
    ];
    for (input, code) in cases {
        let found = codes(home.propose(input));
        assert!(found.iter().any(|(c, _)| c == code), "{code}: {found:?}");
    }
    assert_eq!(home.rows(), [0, 0, 0, 0, 0]);
    // An existing workflow row without a usable active version cannot be modified.
    home.rt.block_on(home.engine.store.execute_batch_for_test(
        "INSERT INTO workflow(id,mode,state,active_version) VALUES ('broken','parallel','enabled',NULL);"
            .into(),
    ));
    assert_eq!(
        codes(home.propose(bytes(&definition("broken", "dates.hour(now) < 12")))),
        [("modification_unsupported".to_owned(), "/id".to_owned())]
    );
    assert_eq!(home.rows(), [0, 0, 0, 1, 0]);
}

// Given a workflow activated at version 1
// When a changed definition with the same id is proposed
// Then version 2 is proposed on base 1, its request binds the base hash, the card names version 2
//   and base version 1, and approval moves the active version, persona and mode, keeping one
//   subscription set and both versions stored
#[test]
fn a_modification_is_based_on_the_active_version_and_replaces_it_on_approval() {
    let home = home();
    let (card1, ..) = home.proposed(bytes(&definition("matin", "dates.hour(now) < 12")));
    home.answer(&card1, "approve");
    let workflow = home.engine.workflow("matin").unwrap().unwrap();
    assert_eq!(workflow.item.active_version, Some(1));
    let base_hash = workflow.definition_hash.clone().unwrap();

    let mut modified = definition("matin", "dates.hour(now) < 11");
    modified["persona"] = json!("coordinator");
    modified["mode"] = json!("queued");
    let (card2, version, reused) = home.proposed(bytes(&modified));
    assert_eq!((version, reused), (2, false));
    let change = card2.change.as_ref().expect("a rendered change");
    assert_eq!(
        (
            change.target_id.as_str(),
            change.version,
            change.base_version
        ),
        ("matin", 2, Some(1))
    );
    assert!(
        change.sentence.contains("dates.hour(now) < 11"),
        "{}",
        change.sentence
    );
    assert_eq!(
        card2.request["base_hash"],
        json!(base_hash),
        "the request binds the active base hash"
    );
    let CardAnswered::Answered(approved) = home.answer(&card2, "approve") else {
        panic!("not approved");
    };
    assert_eq!(approved.state, "approved");
    let workflow = home.engine.workflow("matin").unwrap().unwrap();
    assert_eq!(
        (
            workflow.item.active_version,
            workflow.item.persona.as_deref(),
            workflow.item.mode.as_str(),
            workflow.item.state.as_str()
        ),
        (Some(2), Some("coordinator"), "queued", "enabled")
    );
    assert_eq!(workflow.item.subscriptions.len(), 1);
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM definition_version WHERE target_kind='workflow' AND target_id='matin'"),
        2
    );
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM subscription WHERE workflow_id='matin'"),
        1
    );
    // Approving again does nothing; the old version remains readable.
    assert!(matches!(
        home.answer(&card2, "approve"),
        CardAnswered::NotPending(_)
    ));
}

// Given an active version 1 and a pending modification based on it
// When another version becomes active before the owner answers
// Then the stale card is withdrawn as stale_base, nothing is applied and the workflow stays at 2
#[test]
fn a_moved_workflow_base_withdraws_a_modification_card() {
    let home = home();
    let (card1, ..) = home.proposed(bytes(&definition("matin", "dates.hour(now) < 12")));
    home.answer(&card1, "approve");
    let (pending, ..) = home.proposed(bytes(&definition("matin", "dates.hour(now) < 11")));
    home.rt.block_on(
        home.engine.store.execute_batch_for_test(
            "INSERT INTO definition_version VALUES ('workflow','matin',3,'h3','{}');
         UPDATE workflow SET active_version=3 WHERE id='matin';"
                .into(),
        ),
    );
    let CardAnswered::StaleBase(after) = home.answer(&pending, "approve") else {
        panic!("not stale");
    };
    assert_eq!(after.state, "withdrawn");
    assert_eq!(after.withdrawal.as_deref(), Some("stale_base"));
    assert!(!home.applied(&pending.id));
    assert_eq!(
        home.count("SELECT CAST(active_version AS TEXT) FROM workflow WHERE id='matin'"),
        3
    );
}

// Given an active workflow and a proposed modification refused by the owner
// Then the workflow stays at its active version and its subscriptions are untouched
#[test]
fn a_refused_modification_changes_nothing() {
    let home = home();
    let (card1, ..) = home.proposed(bytes(&definition("matin", "dates.hour(now) < 12")));
    home.answer(&card1, "approve");
    let (card2, ..) = home.proposed(bytes(&definition("matin", "dates.hour(now) < 11")));
    let CardAnswered::Answered(refused) = home.answer(&card2, "refuse") else {
        panic!("not answered");
    };
    assert_eq!(refused.state, "refused");
    let workflow = home.engine.workflow("matin").unwrap().unwrap();
    assert_eq!(workflow.item.active_version, Some(1));
    assert_eq!(workflow.item.subscriptions.len(), 1);
}

// Given an active workflow whose version calls an MCP tool, and a modification removing that call
// When the modification is proposed and approved
// Then the card asks to remove the tool's right and the version activates without it
#[test]
fn a_modification_lists_the_tools_it_removes_from_the_base() {
    let home = home();
    let base = json!({
        "lang": 1, "kind": "workflow", "id": "outil", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "demo.reading@1"}], "limits": {"allowance_s": 60},
        "outputs": {"morning": {"type": "boolean"}},
        "steps": [
            {"id": "call", "tool": {"server": "s", "name": "t", "arguments": {}, "result": {"ok": {"type": "boolean"}}}},
            {"id": "morning_check", "output": {"morning": "True"}}
        ]
    });
    let canonical = assistant_core::canonical::encode(&base).unwrap();
    let stored = String::from_utf8(canonical.bytes.clone()).unwrap();
    let hash = canonical
        .sha256
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    home.rt.block_on(home.engine.store.execute_batch_for_test(format!(
        "INSERT INTO definition_version VALUES ('workflow','outil',1,'{hash}','{{}}');
         INSERT INTO persona(id,state) VALUES ('budget','enabled');
         INSERT INTO workflow(id,persona_id,mode,state,active_version) VALUES ('outil','budget','parallel','enabled',1);
         INSERT INTO subscription(workflow_id,kind,kind_version) VALUES ('outil','demo.reading',1);
         UPDATE definition_version SET definition='{stored}' WHERE target_id='outil' AND version=1;"
    )));
    let value = definition("outil", "dates.hour(now) < 12");
    let (card, version, _) = home.proposed(bytes(&value));
    assert_eq!(version, 2);
    assert_eq!(
        card.change.as_ref().unwrap().rights_delta,
        json!({"added": [], "removed": ["mcp:s/t"]})
    );
    let CardAnswered::Answered(_) = home.answer(&card, "approve") else {
        panic!("not approved");
    };
    assert_eq!(
        home.engine
            .workflow("outil")
            .unwrap()
            .unwrap()
            .item
            .active_version,
        Some(2)
    );
}

// Given an empty home
// When a valid workflow is proposed, then the same definition written differently
// Then version 1 has one pending card bound to the canonical change, and the second proposal
//   returns that same card
#[test]
fn a_valid_proposal_is_one_version_and_one_bound_card() {
    let home = home();
    let value = definition("matin", "dates.hour(now) < 12");
    let (card, version, reused) = home.proposed(bytes(&value));
    assert_eq!((version, reused), (1, false));
    assert_eq!(card.state, "pending");
    assert_eq!(card.options, ["approve"]);
    let change = card.change.clone().expect("a rendered change");
    assert_eq!(
        (
            change.target_kind.as_str(),
            change.target_id.as_str(),
            change.version
        ),
        ("workflow", "matin", 1)
    );
    assert_eq!(change.base_version, None);
    assert_eq!(change.rights_delta, json!({"added": [], "removed": []}));
    assert!(change.affected_readers.is_empty());
    assert!(
        change.sentence.contains("demo.reading@1"),
        "{}",
        change.sentence
    );
    assert!(change.definition.contains("\"morning_check\""));
    let request = cards::change_request(
        "workflow",
        "matin",
        None,
        &change.proposed_hash,
        &json!({"added": [], "removed": []}),
    );
    assert_eq!(card.request, request);
    assert_eq!(card.binding, cards::digest(&request).unwrap());
    assert_eq!(home.rows(), [1, 1, 1, 0, 0]);

    // Keys reordered and the default mode left out: the same canonical definition.
    let mut equivalent = value.as_object().unwrap().clone();
    equivalent.remove("mode");
    let text = serde_json::to_string(&equivalent).unwrap();
    let (again, version, reused) = home.proposed(text.into_bytes());
    assert_eq!(
        (again.id.as_str(), version, reused),
        (card.id.as_str(), 1, true)
    );
    assert_eq!(home.rows(), [1, 1, 1, 0, 0]);
}

// Given a pending card for version 1
// When a changed definition is proposed and the owner approves it
// Then version 2 replaces card 1, and approving activates version 2 with its subscription,
//   applied once
#[test]
fn a_changed_proposal_replaces_the_card_and_approval_activates_that_version() {
    let home = home();
    let (first, ..) = home.proposed(bytes(&definition("matin", "dates.hour(now) < 12")));
    let (second, version, _) = home.proposed(bytes(&definition("matin", "dates.hour(now) < 11")));
    assert_eq!(version, 2);
    let first = home.card(&first.id);
    assert_eq!(first.state, "withdrawn");
    assert_eq!(first.replaced_by.as_deref(), Some(second.id.as_str()));
    assert_eq!(first.withdrawal.as_deref(), Some("replaced"));
    assert!(matches!(
        home.answer(&first, "approve"),
        CardAnswered::Withdrawn(_)
    ));

    let CardAnswered::Answered(card) = home.answer(&second, "approve") else {
        panic!("not answered");
    };
    assert_eq!(
        (
            card.state.as_str(),
            card.answer.as_deref(),
            card.surface.as_deref()
        ),
        ("approved", Some("approve"), Some("web"))
    );
    assert!(home.applied(&second.id));
    assert_eq!(home.rows(), [2, 2, 2, 1, 1]);
    let workflows = home.engine.workflows(&WorkflowQuery::default()).unwrap();
    let item = &workflows.items[0];
    assert_eq!(
        (item.id.as_str(), item.state.as_str(), item.active_version),
        ("matin", "enabled", Some(2))
    );
    assert_eq!(item.subscriptions[0].kind, "demo.reading");
    // A second click is told the card was answered; nothing is applied twice.
    assert!(matches!(
        home.answer(&second, "approve"),
        CardAnswered::NotPending(_)
    ));
    assert_eq!(home.rows(), [2, 2, 2, 1, 1]);
}

// Given a refused proposal
// When the same workflow is proposed again
// Then it takes the next number and the refused version is kept
#[test]
fn a_refused_version_is_kept_and_the_next_proposal_takes_the_next_number() {
    let home = home();
    let (card, ..) = home.proposed(bytes(&definition("matin", "dates.hour(now) < 12")));
    let CardAnswered::Answered(refused) = home.answer(&card, "refuse") else {
        panic!("not answered");
    };
    assert_eq!((refused.state.as_str(), refused.answer), ("refused", None));
    assert!(!home.applied(&card.id));
    let (again, version, reused) =
        home.proposed(bytes(&definition("matin", "dates.hour(now) < 12")));
    assert_eq!((version, reused), (2, false));
    assert_ne!(again.id, card.id);
    assert_eq!(home.rows(), [2, 2, 2, 0, 0]);
}

// Given a pending proposal
// When a workflow with the same id appears before the approval
// Then the approval applies nothing, the card is withdrawn and that is committed
#[test]
fn a_moved_base_withdraws_the_card() {
    let home = home();
    let (card, ..) = home.proposed(bytes(&definition("matin", "dates.hour(now) < 12")));
    home.rt.block_on(home.engine.store.execute_batch_for_test(
        "INSERT INTO workflow(id,mode,state,active_version) VALUES ('matin','queued','disabled',1);"
            .into(),
    ));
    let CardAnswered::StaleBase(after) = home.answer(&card, "approve") else {
        panic!("not stale");
    };
    assert_eq!(after.state, "withdrawn");
    assert_eq!(after.withdrawal.as_deref(), Some("stale_base"));
    assert_eq!(home.card(&card.id).state, "withdrawn");
    assert!(!home.applied(&card.id));
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM workflow WHERE state='enabled'"),
        0
    );
}

// Given a pending proposal whose stored version was altered
// When the owner approves it
// Then the card shows no change, the approval is refused as invalidated (not a moved base), and
//   the card is withdrawn
#[test]
fn an_altered_version_is_invalidated() {
    let home = home();
    let (card, ..) = home.proposed(bytes(&definition("matin", "dates.hour(now) < 12")));
    home.rt.block_on(
        home.engine.store.execute_batch_for_test(
            "UPDATE definition_version SET definition=replace(definition,'< 12','< 13')
         WHERE target_kind='workflow';"
                .into(),
        ),
    );
    assert_eq!(home.card(&card.id).change, None);
    let CardAnswered::Invalidated(after) = home.answer(&card, "approve") else {
        panic!("not invalidated");
    };
    assert_eq!(after.state, "withdrawn");
    assert_eq!(after.withdrawal.as_deref(), Some("invalidated"));
    assert_eq!(home.rows()[3], 0);
}

// Given a pending proposal and a writer busy with another job
// When the owner's approval is submitted before the deadline, waits in the writer's queue, and
//   the deadline passes before the writer takes it
// Then the card is expired, nothing is applied, and both hold after reopening the database
#[test]
fn an_answer_queued_before_the_deadline_and_processed_at_it_expires_the_card() {
    let home = home();
    let (card, ..) = home.proposed(bytes(&definition("matin", "dates.hour(now) < 12")));
    let outcome = home.rt.block_on(async {
        let (started, held) = tokio::sync::oneshot::channel();
        let (release, gate) = std::sync::mpsc::channel();
        let store = home.engine.store.clone();
        let seen = store.enqueued_for_test();
        let hold = tokio::spawn(async move { store.hold_writer_for_test(started, gate).await });
        held.await.unwrap();
        // Submitted one second before the deadline; it waits behind the held job.
        home.clock.advance(HOUR - Duration::from_secs(1));
        let engine = home.engine.clone();
        let (id, binding) = (card.id.clone(), card.binding.clone());
        let answer = tokio::spawn(async move {
            engine
                .answer_card(&id, &binding, "approve", Surface::Web)
                .await
                .unwrap()
        });
        // Both the held job and the answer are in the writer's queue before the deadline.
        home.engine.store.wait_enqueued_for_test(seen + 1).await;
        assert!(!answer.is_finished());
        home.clock.advance(Duration::from_secs(1));
        release.send(()).unwrap();
        hold.await.unwrap();
        answer.await.unwrap()
    });
    let CardAnswered::NotPending(after) = outcome else {
        panic!("not expired: {outcome:?}");
    };
    assert_eq!(after.state, "expired");
    let Home {
        _dir: dir, engine, ..
    } = home;
    engine.close();
    let reopened = Engine::open(dir.path().join("engine.db")).unwrap();
    let card = reopened.card(&card.id).unwrap().unwrap();
    assert_eq!((card.state.as_str(), card.answered_at), ("expired", None));
    assert!(
        reopened
            .workflows(&WorkflowQuery::default())
            .unwrap()
            .items
            .is_empty()
    );
}

// Given a pending card past its deadline
// When the same definition is proposed again
// Then the old card is expired, not reused nor withdrawn, and a new version gets a new card
#[test]
fn an_expired_card_is_never_reused() {
    let home = home();
    let value = definition("matin", "dates.hour(now) < 12");
    let (card, ..) = home.proposed(bytes(&value));
    home.clock.advance(HOUR + Duration::from_secs(1));
    let (again, version, reused) = home.proposed(bytes(&value));
    assert_eq!((version, reused), (2, false));
    assert_ne!(again.id, card.id);
    let old = home.card(&card.id);
    assert_eq!((old.state.as_str(), old.replaced_by), ("expired", None));
}

// Given a pending proposal
// When an approval and a refusal race
// Then exactly one wins; the workflow exists only if the approval won, applied once
#[test]
fn of_two_racing_answers_one_wins_and_applies_once() {
    for first in ["approve", "refuse"] {
        let home = home();
        let (card, ..) = home.proposed(bytes(&definition("matin", "dates.hour(now) < 12")));
        let second = if first == "approve" {
            "refuse"
        } else {
            "approve"
        };
        let (a, b) = home.rt.block_on(async {
            tokio::join!(
                home.engine
                    .answer_card(&card.id, &card.binding, first, Surface::Web),
                home.engine
                    .answer_card(&card.id, &card.binding, second, Surface::Telegram),
            )
        });
        assert!(matches!(a.unwrap(), CardAnswered::Answered(_)));
        assert!(matches!(b.unwrap(), CardAnswered::NotPending(_)));
        let workflows = i64::from(first == "approve");
        assert_eq!(home.rows()[3], workflows);
        assert_eq!(home.applied(&card.id), first == "approve");
    }
}

// Given a pending proposal whose activation fails inside the transaction
// When the owner approves, then retries once the failure is gone
// Then the first approval leaves the card pending with nothing applied, and the retry applies
//   it once
#[test]
fn a_failed_activation_rolls_back_and_a_replay_applies_once() {
    let home = home();
    let (card, ..) = home.proposed(bytes(&definition("matin", "dates.hour(now) < 12")));
    home.rt.block_on(
        home.engine.store.execute_batch_for_test(
            "CREATE TRIGGER refuse_workflow BEFORE INSERT ON workflow
         BEGIN SELECT RAISE(ABORT, 'refused for the test'); END;"
                .into(),
        ),
    );
    let failed =
        home.rt.block_on(
            home.engine
                .answer_card(&card.id, &card.binding, "approve", Surface::Web),
        );
    assert!(failed.is_err());
    let pending = home.card(&card.id);
    assert_eq!((pending.state.as_str(), pending.answer), ("pending", None));
    assert!(!home.applied(&card.id));
    home.rt.block_on(
        home.engine
            .store
            .execute_batch_for_test("DROP TRIGGER refuse_workflow;".into()),
    );
    assert!(matches!(
        home.answer(&card, "approve"),
        CardAnswered::Answered(_)
    ));
    assert!(matches!(
        home.answer(&card, "approve"),
        CardAnswered::NotPending(_)
    ));
    assert_eq!(home.rows(), [1, 1, 1, 1, 1]);
}

// Given a pending card
// When the owner answers with a binding of another version or an option it does not offer
// Then nothing is recorded
#[test]
fn a_wrong_binding_or_option_records_nothing() {
    let home = home();
    let (card, ..) = home.proposed(bytes(&definition("matin", "dates.hour(now) < 12")));
    let mut other = card.clone();
    other.binding = "0".repeat(64);
    assert!(matches!(
        home.answer(&other, "approve"),
        CardAnswered::Changed(_)
    ));
    assert!(matches!(
        home.answer(&card, "Activer"),
        CardAnswered::UnknownOption
    ));
    let missing = CardItem {
        id: "missing".into(),
        ..card.clone()
    };
    assert!(matches!(
        home.answer(&missing, "approve"),
        CardAnswered::Missing
    ));
    assert_eq!(home.card(&card.id).state, "pending");
    assert_eq!(
        home.engine
            .cards(&CardQuery::default())
            .unwrap()
            .items
            .len(),
        1
    );
}
