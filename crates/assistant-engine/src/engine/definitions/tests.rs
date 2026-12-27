use super::*;
use crate::Engine;
use crate::cards::{self, Surface};
use crate::test_support::clock::ControlledClock;
use assistant_api::web::{CardQuery, WorkflowQuery};
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 2026-12-09 10:00 in Paris (UTC+1), a card expires a day later.
fn morning() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_796_806_800)
}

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
        "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition) VALUES ('event_kind','demo.reading',1,'kind','{}');".into(),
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

    /// Approve `card` as an owner shown the withdrawn rights it names.
    fn approve_restoring(&self, card: &CardItem) -> CardAnswered {
        let shown = self.engine.card(&card.id).unwrap().unwrap();
        let restores = shown.change.unwrap().withdrawn_rights;
        assert!(!restores.is_empty());
        self.rt
            .block_on(self.engine.answer_card_restoring(
                &card.id,
                &card.binding,
                "approve",
                Surface::Web,
                restores,
            ))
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
    unsupported["steps"] = json!([{"id": "a", "schedule": {}}]);
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (
            b"{\"lang\":1,\"kind\":\"workflow\",\"id\":\"a\",\"id\":\"b\"}".to_vec(),
            "parse",
        ),
        (b"not json".to_vec(), "parse"),
        (bytes(&asks_rights), "unsupported_rights_delta"),
        (bytes(&twice), "duplicate_subscription"),
        (bytes(&unsupported), "schema"),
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
        change.definition.contains("dates.hour(now) < 11"),
        "{}",
        change.definition
    );
    // Only an expression changed: the card can say that the sentence did not.
    assert_eq!(change.does, "Note le résultat morning.");
    assert_eq!(change.starts, "Quand un événement demo.reading@1 arrive");
    assert_eq!(change.base_sentence.as_ref(), Some(&change.sentence));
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
            "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition) VALUES ('workflow','matin',3,'h3','{}');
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
        "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition) VALUES ('workflow','outil',1,'{hash}','{{}}');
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
    assert_eq!(change.affected_readers, Some(vec![]));
    // Empty because it was looked for: with a workflow that cannot be read, nothing is claimed.
    let broken = |sql: &str| {
        home.rt
            .block_on(home.engine.store.execute_batch_for_test(sql.into()));
        let card = home.engine.card(&card.id).unwrap().unwrap();
        card.change.unwrap().affected_readers
    };
    assert_eq!(
        broken(
            "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition) VALUES ('workflow','casse',1,'h','{}');
             INSERT INTO workflow(id,mode,state,active_version) VALUES ('casse','parallel','enabled',1);"
        ),
        None
    );
    assert_eq!(
        broken(
            "DELETE FROM workflow WHERE id='casse';
             DELETE FROM definition_version WHERE target_id='casse';"
        ),
        Some(vec![])
    );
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
        home.clock
            .advance(crate::cards::CARD_LIFETIME - Duration::from_secs(1));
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
    home.clock
        .advance(crate::cards::CARD_LIFETIME + Duration::from_secs(1));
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

// --- Version history and rollback -----------------------------------------------------------

/// Approve every definition in turn as a version of workflow `matin`.
fn approve_all(home: &Home, expressions: &[&str]) -> Vec<CardItem> {
    expressions
        .iter()
        .map(|expression| {
            let (card, ..) = home.proposed(bytes(&definition("matin", expression)));
            let CardAnswered::Answered(approved) = home.answer(&card, "approve") else {
                panic!("not approved");
            };
            *approved
        })
        .collect()
}

fn pretty(value: &serde_json::Value) -> String {
    serde_json::to_string_pretty(value).unwrap()
}

fn rolled_back(home: &Home, version: u64) -> (CardItem, u64, bool) {
    match home
        .rt
        .block_on(home.engine.propose_workflow_rollback("matin", version))
        .unwrap()
    {
        Proposal::Proposed {
            card,
            version,
            reused,
        } => (*card, version, reused),
        Proposal::Invalid(errors) => panic!("refused: {errors:?}"),
    }
}

fn refusal(home: &Home, id: &str, version: u64) -> (String, String) {
    match home
        .rt
        .block_on(home.engine.propose_workflow_rollback(id, version))
        .unwrap()
    {
        Proposal::Invalid(errors) => {
            assert_eq!(errors.len(), 1, "{errors:?}");
            (errors[0].code.clone(), errors[0].path.clone())
        }
        other => panic!("accepted: {other:?}"),
    }
}

// Given a workflow activated at version 1, modified to 2 and 3, a refused version 4 and a
//   version 5 whose card waits past its deadline
// When its versions are listed
// Then they come newest first with the hash, the base the change was proposed on, whether each is
//   the active one, its sentence and the state of its card (a late pending card reads expired);
//   an unknown workflow, and one whose first version is only proposed, list nothing
#[test]
fn versions_are_listed_newest_first_with_their_base_and_card_state() {
    let home = home();
    let cards = approve_all(
        &home,
        &[
            "dates.hour(now) < 12",
            "dates.hour(now) < 11",
            "dates.hour(now) < 10",
        ],
    );
    let (refused, ..) = home.proposed(bytes(&definition("matin", "dates.hour(now) < 9")));
    home.answer(&refused, "refuse");
    let (late, ..) = home.proposed(bytes(&definition("matin", "dates.hour(now) < 8")));
    assert_eq!(late.state, "pending");

    let listed = |home: &Home| home.engine.workflow_versions("matin").unwrap().unwrap();
    let versions = listed(&home);
    let summary: Vec<_> = versions
        .iter()
        .map(|v| (v.version, v.base_version, v.active, v.state.as_deref()))
        .collect();
    assert_eq!(
        summary,
        [
            (5, Some(3), false, Some("pending")),
            (4, Some(3), false, Some("refused")),
            (3, Some(2), true, Some("approved")),
            (2, Some(1), false, Some("approved")),
            (1, None, false, Some("approved")),
        ]
    );
    for (version, card) in versions[2..].iter().zip(cards.iter().rev()) {
        assert_eq!(version.card_id.as_deref(), Some(card.id.as_str()));
        assert_eq!(
            Some(&version.hash),
            card.change.as_ref().map(|change| &change.proposed_hash)
        );
        assert!(version.created_at.is_some());
    }
    assert!(
        versions[2]
            .sentence
            .as_deref()
            .is_some_and(|s| s.contains("note le résultat morning")),
        "{:?}",
        versions[2].sentence
    );
    assert!(versions.iter().all(|v| v.hash.len() == 64));
    let workflow = home.engine.workflow("matin").unwrap().unwrap();
    assert_eq!(
        Some(&versions[2].hash),
        workflow.definition_hash.as_ref(),
        "the active entry carries the hash the workflow detail shows"
    );

    home.clock
        .advance(crate::cards::CARD_LIFETIME + Duration::from_secs(1));
    assert_eq!(listed(&home)[0].state.as_deref(), Some("expired"));

    assert!(home.engine.workflow_versions("nope").unwrap().is_none());
    home.proposed(bytes(&definition("neuf", "dates.hour(now) < 12")));
    assert!(home.engine.workflow_versions("neuf").unwrap().is_none());
}

// Given versions 1, 2 and 3 with 3 active, the workflow disabled by the owner and a persona,
//   mode and subscription that differ between versions
// When version 1 is proposed again
// Then version 4 is proposed on base 3 with version 3 as the card's base definition and version
//   1's exact content as its definition, its request binds version 3's hash and version 1's hash,
//   and nothing is active before approval; approving activates version 4 with version 1's
//   canonical content, persona, mode and subscriptions, keeps the workflow disabled, and leaves
//   every earlier version stored
#[test]
fn a_rollback_proposes_the_old_content_as_the_next_version_and_activates_only_when_approved() {
    let home = home();
    approve_all(&home, &["dates.hour(now) < 12"]);
    let mut second = definition("matin", "dates.hour(now) < 11");
    second["persona"] = json!("coordinator");
    second["mode"] = json!("queued");
    second["subscribe"] = json!([]);
    let (card, ..) = home.proposed(bytes(&second));
    home.answer(&card, "approve");
    approve_all(&home, &["dates.hour(now) < 10"]);
    home.rt.block_on(
        home.engine.store.execute_batch_for_test(
            "UPDATE workflow SET state='disabled' WHERE id='matin';".into(),
        ),
    );
    let v1 = home.engine.workflow_versions("matin").unwrap().unwrap()[2].clone();
    let base_hash = home
        .engine
        .workflow("matin")
        .unwrap()
        .unwrap()
        .definition_hash
        .unwrap();

    let (card, version, reused) = rolled_back(&home, 1);
    assert_eq!((version, reused), (4, false));
    assert_eq!(card.state, "pending");
    let change = card.change.as_ref().expect("a rendered change");
    assert_eq!(
        (
            change.version,
            change.base_version,
            change.target_id.as_str()
        ),
        (4, Some(3), "matin")
    );
    assert_eq!(change.proposed_hash, v1.hash);
    assert_eq!(card.request["base_hash"], json!(base_hash));
    assert_eq!(card.request["proposed_hash"], json!(v1.hash));
    let first = definition("matin", "dates.hour(now) < 12");
    let third = definition("matin", "dates.hour(now) < 10");
    assert_eq!(change.definition, pretty(&first));
    assert_eq!(
        change.base_definition.as_deref(),
        Some(pretty(&third).as_str())
    );
    assert_eq!(change.rights_delta, json!({"added": [], "removed": []}));
    assert_eq!(
        home.count("SELECT CAST(active_version AS TEXT) FROM workflow WHERE id='matin'"),
        3
    );

    // The same rollback asked again returns the card already pending, storing nothing.
    let rows = home.rows();
    let (again, version, reused) = rolled_back(&home, 1);
    assert_eq!(
        (again.id.as_str(), version, reused),
        (card.id.as_str(), 4, true)
    );
    assert_eq!(home.rows(), rows);

    let CardAnswered::Answered(approved) = home.answer(&card, "approve") else {
        panic!("not approved");
    };
    assert_eq!(approved.state, "approved");
    assert!(home.applied(&card.id));
    let workflow = home.engine.workflow("matin").unwrap().unwrap();
    assert_eq!(
        (
            workflow.item.active_version,
            workflow.item.persona.as_deref(),
            workflow.item.mode.as_str(),
            workflow.item.state.as_str(),
            workflow.item.subscriptions.len()
        ),
        (Some(4), Some("budget"), "parallel", "disabled", 1)
    );
    assert_eq!(workflow.definition_hash.as_deref(), Some(v1.hash.as_str()));
    let stored = home.engine.workflow_definition("matin").unwrap().unwrap();
    assert_eq!(stored.version, 4);
    assert_eq!(stored.definition, first);
    // The canonical text of version 4 is byte for byte the text of version 1.
    assert_eq!(
        home.count(
            "SELECT CAST(COUNT(DISTINCT definition) AS TEXT) FROM definition_version
             WHERE target_id='matin' AND version IN (1,4)"
        ),
        1
    );
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM definition_version WHERE target_id='matin'"),
        4
    );
    let versions = home.engine.workflow_versions("matin").unwrap().unwrap();
    assert_eq!(
        versions
            .iter()
            .map(|v| (v.version, v.active))
            .collect::<Vec<_>>(),
        [(4, true), (3, false), (2, false), (1, false)]
    );
    assert_eq!(versions[0].base_version, Some(3));
}

// Given an active version, a version with the same content under another number, an unknown
//   version and unknown workflows
// When each is proposed as a rollback
// Then each is refused with its stable code and nothing is stored
#[test]
fn a_rollback_to_nothing_new_is_refused_without_storing_anything() {
    let home = home();
    approve_all(
        &home,
        &[
            "dates.hour(now) < 12",
            "dates.hour(now) < 11",
            "dates.hour(now) < 12",
        ],
    );
    let rows = home.rows();
    // Version 3 is active; version 1 has exactly its content.
    for version in [3, 1] {
        assert_eq!(
            refusal(&home, "matin", version),
            ("already_active".to_owned(), "/version".to_owned())
        );
    }
    for version in [0, 4, u64::MAX] {
        assert_eq!(
            refusal(&home, "matin", version),
            ("unknown_version".to_owned(), "/version".to_owned())
        );
    }
    assert_eq!(
        refusal(&home, "nope", 1),
        ("not_found".to_owned(), "/id".to_owned())
    );
    assert_eq!(home.rows(), rows);
    // Version 2 differs from the active one and is accepted.
    assert_eq!(rolled_back(&home, 2).1, 4);
}

// Given a pending rollback card
// When another version becomes active before the owner answers
// Then the approval is withdrawn as stale_base and nothing is applied
#[test]
fn a_rollback_card_goes_stale_when_another_version_activates() {
    let home = home();
    approve_all(&home, &["dates.hour(now) < 12", "dates.hour(now) < 11"]);
    let (card, version, _) = rolled_back(&home, 1);
    assert_eq!(version, 3);
    home.rt.block_on(
        home.engine.store.execute_batch_for_test(
            "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition) VALUES ('workflow','matin',4,'h4','{}');
             UPDATE workflow SET active_version=4 WHERE id='matin';"
                .into(),
        ),
    );
    let CardAnswered::StaleBase(after) = home.answer(&card, "approve") else {
        panic!("not stale");
    };
    assert_eq!(after.withdrawal.as_deref(), Some("stale_base"));
    assert!(!home.applied(&card.id));
    assert_eq!(
        home.count("SELECT CAST(active_version AS TEXT) FROM workflow WHERE id='matin'"),
        4
    );
}

/// A host whose one tool, `s/t`, the Budget persona can call only while `offered` holds.
struct Shelf {
    offered: std::sync::atomic::AtomicBool,
}

impl crate::ports::actuator::Actuator for Shelf {
    type Request = crate::ports::tools::ToolRequest;
    type Response = crate::ports::tools::ToolAnswer;
    type Error = crate::ports::tools::ToolFailure;

    fn perform(
        &self,
        _permit: crate::Permit,
        _request: Self::Request,
    ) -> crate::ports::actuator::ActuatorFuture<'_, Self::Response, Self::Error> {
        Box::pin(async {
            crate::ports::actuator::EffectOutcome::Failed(
                crate::ports::tools::ToolFailure::Unavailable("not used".into()),
            )
        })
    }
}

impl crate::ports::tools::PersonaTools for Shelf {
    fn describe(
        &self,
        persona: &str,
        server: &str,
        name: &str,
    ) -> Option<crate::ports::tools::ToolDescription> {
        (self.offered.load(std::sync::atomic::Ordering::SeqCst)
            && persona == "budget"
            && (server, name) == ("s", "t"))
            .then(Default::default)
    }
}

// Given version 1 calling the MCP tool s/t, then version 2 without it, active
// When version 1 is proposed again, then the host stops offering the tool and version 1 is
//   proposed once more
// Then the first card adds the tool's right, and approving it grants the call to version 3; the
//   second is refused with the validator's diagnostic, with nothing stored
#[test]
fn a_rollback_recomputes_the_rights_and_is_refused_once_the_catalogue_drops_the_tool() {
    let home = home();
    let shelf = Arc::new(Shelf {
        offered: true.into(),
    });
    home.engine.set_tools(shelf.clone());
    let mut with_tool = definition("matin", "True");
    with_tool["steps"] = json!([
        {"id": "call", "tool": {"server": "s", "name": "t", "arguments": {}, "result": {"ok": {"type": "boolean"}}}},
        {"id": "morning_check", "output": {"morning": "True"}}
    ]);
    let (card, ..) = home.proposed(bytes(&with_tool));
    assert_eq!(
        card.change.as_ref().unwrap().rights_delta,
        json!({"added": ["mcp:s/t"], "removed": []})
    );
    home.answer(&card, "approve");
    let (card, ..) = home.proposed(bytes(&definition("matin", "dates.hour(now) < 12")));
    assert_eq!(
        card.change.as_ref().unwrap().rights_delta,
        json!({"added": [], "removed": ["mcp:s/t"]})
    );
    home.answer(&card, "approve");

    let (card, version, _) = rolled_back(&home, 1);
    assert_eq!(version, 3);
    assert_eq!(
        card.change.as_ref().unwrap().rights_delta,
        json!({"added": ["mcp:s/t"], "removed": []})
    );
    home.answer(&card, "approve");
    assert_eq!(
        home.count(
            "SELECT CAST(COUNT(*) AS TEXT) FROM grant_right
             WHERE holder_id='matin' AND definition_version=3 AND right_name='call'"
        ),
        1
    );

    // Back to the tool-less version 2 is a plain modification again; the tool is then gone.
    let (card, version, _) = rolled_back(&home, 2);
    assert_eq!(version, 4);
    home.answer(&card, "approve");
    shelf
        .offered
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let rows = home.rows();
    let codes = codes(
        home.rt
            .block_on(home.engine.propose_workflow_rollback("matin", 1))
            .unwrap(),
    );
    assert!(
        codes.iter().any(|(code, _)| code == "unavailable_tool"),
        "{codes:?}"
    );
    assert_eq!(home.rows(), rows);
}

/// A source document: one fixed feed fetch on a cron schedule whose payload carries a required
/// string id.
fn source_definition(id: &str, url: &str) -> serde_json::Value {
    json!({
        "lang": 1,
        "kind": "source",
        "id": id,
        "description": "Lit le flux des prix",
        "schedule": {"expression": "0 8 * * *", "timezone": "Europe/Paris"},
        "fetch": {"url": url},
        "program": "source['body']",
        "event": {
            "payload": {
                "type": "object",
                "properties": {
                    "id": {"type": "string"},
                    "amount": {"type": "number"}
                },
                "required": ["id"]
            },
            "id_field": "id"
        }
    })
}

/// A workflow woken by `source.prices@1` that reads its payload.
fn prices_reader() -> serde_json::Value {
    json!({
        "lang": 1,
        "kind": "workflow",
        "id": "prices-reader",
        "persona": "budget",
        "mode": "parallel",
        "sensitivity": "private",
        "inputs": [],
        "subscribe": [{"event": "source.prices@1"}],
        "limits": {"allowance_s": 60},
        "outputs": {"id": {"type": "string"}},
        "steps": [{"id": "read", "output": {"id": "event.payload.id"}}]
    })
}

fn proposed_source(home: &Home, document: &serde_json::Value) -> (CardItem, u64) {
    match home
        .rt
        .block_on(home.engine.propose_source(bytes(document)))
        .unwrap()
    {
        Proposal::Proposed { card, version, .. } => (*card, version),
        Proposal::Invalid(errors) => panic!("refused: {errors:?}"),
    }
}

fn source_configuration(home: &Home) -> serde_json::Value {
    let text = home
        .engine
        .store
        .text_for_test("SELECT configuration FROM source WHERE id='source.prices'")
        .unwrap();
    serde_json::from_str(&text).unwrap()
}

fn installed_kind(home: &Home) -> String {
    home.engine
        .store
        .text_for_test(
            "SELECT definition FROM definition_version
             WHERE target_kind='event_kind' AND target_id='source.prices' AND version=1",
        )
        .unwrap()
}

// Given a valid source definition and no installed source or event kind
// When it is proposed
// Then a pending card carries the source definition and its net origin right; before approval a
//   workflow subscribing to the kind is refused
// When the owner approves the card
// Then the event kind is installed server-built with the declared payload, the http input source
//   row exists at active version 1 and generation 1 with health untouched, and the reader workflow
//   validates
#[test]
fn a_source_proposal_approves_into_its_event_kind_and_source_row() {
    let home = home();
    let document = source_definition("prices", "https://Example.ORG/feed.json");
    let (card, version) = proposed_source(&home, &document);
    assert_eq!(version, 1);
    assert_eq!(card.state, "pending");
    let change = card.change.as_ref().expect("a rendered change");
    assert_eq!(change.target_kind, "source");
    assert_eq!(change.target_id, "source.prices");
    assert_eq!(
        change.rights_delta,
        json!({"added": ["net:https://example.org"], "removed": []})
    );
    let shown: Value = serde_json::from_str(&change.definition).unwrap();
    assert_eq!(shown["kind"], "source");
    assert_eq!(shown["program"], "source['body']");

    let before = codes(home.propose(bytes(&prices_reader())));
    assert!(
        before
            .iter()
            .any(|(code, path)| code == "unapproved_subscription" && path == "/subscribe/0/event"),
        "{before:?}"
    );
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM source WHERE id='source.prices'"),
        0
    );
    assert_eq!(
        home.count(
            "SELECT CAST(COUNT(*) AS TEXT) FROM definition_version
             WHERE target_kind='event_kind' AND target_id='source.prices'"
        ),
        0
    );

    let CardAnswered::Answered(after) = home.answer(&card, "approve") else {
        panic!("not approved");
    };
    assert_eq!(after.state, "approved");
    let row: Value = serde_json::from_str(
        &home
            .engine
            .store
            .text_for_test(
                "SELECT json_object('kind',kind,'health',health) FROM source WHERE id='source.prices'",
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(row["kind"], "http_input");
    assert_eq!(row["health"], "unknown");
    assert_eq!(
        source_configuration(&home),
        json!({"active_version": 1, "generation": 1, "state": "active"})
    );
    let kind: Value = serde_json::from_str(&installed_kind(&home)).unwrap();
    assert_eq!(kind["server_built"], true);
    assert_eq!(kind["payload"], document["event"]["payload"]);

    let Proposal::Proposed { card: reader, .. } = home.propose(bytes(&prices_reader())) else {
        panic!("the reader workflow was refused");
    };
    assert_eq!(reader.state, "pending");
}

// Given an approved source at version 1 and generation 1
// When version 2 keeps the payload schema and is approved
// Then it activates and advances the generation, leaving the one installed kind
// When version 3 changes the payload schema and is approved
// Then the approval is refused with its stable code and nothing changes
#[test]
fn a_later_source_version_keeps_the_payload_schema_and_advances_the_generation() {
    let home = home();
    let document = source_definition("prices", "https://example.org/feed.json");
    let (card, _) = proposed_source(&home, &document);
    assert!(matches!(
        home.answer(&card, "approve"),
        CardAnswered::Answered(_)
    ));
    let mut next = source_definition("prices", "https://example.org/feed.json");
    next["description"] = json!("Lit le nouveau flux des prix");
    let (second, version) = proposed_source(&home, &next);
    assert_eq!(version, 2);
    let change = second.change.as_ref().expect("a rendered change");
    assert_eq!(change.base_version, Some(1));
    assert_eq!(change.rights_delta, json!({"added": [], "removed": []}));
    assert!(matches!(
        home.answer(&second, "approve"),
        CardAnswered::Answered(_)
    ));
    assert_eq!(
        source_configuration(&home),
        json!({"active_version": 2, "generation": 2, "state": "active"})
    );
    assert_eq!(
        home.count(
            "SELECT CAST(COUNT(*) AS TEXT) FROM definition_version
             WHERE target_kind='event_kind' AND target_id='source.prices'"
        ),
        1
    );
    let installed = installed_kind(&home);

    let mut widened = source_definition("prices", "https://example.org/feed.json");
    widened["event"]["payload"]["properties"]["currency"] = json!({"type": "string"});
    let (third, version) = proposed_source(&home, &widened);
    assert_eq!(version, 3);
    let CardAnswered::Rejected(errors) = home.answer(&third, "approve") else {
        panic!("a changed payload schema was accepted");
    };
    assert!(
        errors
            .iter()
            .any(|error| error.code == "event_kind_schema_mismatch"
                && error.path == "/event/payload"),
        "{errors:?}"
    );
    assert_eq!(
        source_configuration(&home),
        json!({"active_version": 2, "generation": 2, "state": "active"})
    );
    assert_eq!(installed_kind(&home), installed);
    assert_eq!(home.card(&third.id).state, "pending");
    assert!(!home.applied(&third.id));
}

// Given an approved source and a pending version 2 card based on version 1
// When the source's active version moves to 2 before the owner answers
// Then the card is withdrawn as stale_base and nothing is applied
#[test]
fn a_source_card_is_withdrawn_as_stale_when_the_active_version_moves() {
    let home = home();
    let document = source_definition("prices", "https://example.org/feed.json");
    let (card, _) = proposed_source(&home, &document);
    assert!(matches!(
        home.answer(&card, "approve"),
        CardAnswered::Answered(_)
    ));
    let mut next = source_definition("prices", "https://example.org/feed.json");
    next["description"] = json!("Lit le nouveau flux des prix");
    let (pending, _) = proposed_source(&home, &next);
    home.rt
        .block_on(home.engine.store.execute_batch_for_test(
            "UPDATE source SET configuration='{\"active_version\":2,\"generation\":2,\"state\":\"active\"}'
             WHERE id='source.prices';"
                .into(),
        ));
    let CardAnswered::StaleBase(after) = home.answer(&pending, "approve") else {
        panic!("not stale");
    };
    assert_eq!(after.withdrawal.as_deref(), Some("stale_base"));
    assert!(!home.applied(&pending.id));
    assert_eq!(
        source_configuration(&home),
        json!({"active_version": 2, "generation": 2, "state": "active"})
    );
}

// Given an approved HTTP input source
// When the sources list is read
// Then it names the source with its active version, generation, state and health
#[test]
fn the_sources_list_shows_approved_http_inputs() {
    let home = home();
    let document = source_definition("prices", "https://example.org/feed.json");
    let (card, _) = proposed_source(&home, &document);
    assert!(matches!(
        home.answer(&card, "approve"),
        CardAnswered::Answered(_)
    ));
    let sources = home.engine.sources().unwrap();
    assert_eq!(
        sources,
        vec![assistant_api::web::SourceItem {
            id: "source.prices".into(),
            active_version: 1,
            generation: 1,
            state: "active".into(),
            health: "unknown".into(),
            last_success: None,
            last_error: None,
            last_error_at: None,
        }]
    );
}

fn source_health(home: &Home) -> serde_json::Value {
    serde_json::from_str(
        &home
            .engine
            .store
            .text_for_test(
                "SELECT json_object('health',health,'last_error',last_error,
                   'last_success',last_success IS NOT NULL)
                 FROM source WHERE id='source.prices'",
            )
            .unwrap(),
    )
    .unwrap()
}

// Given an approved source with a workflow subscribed to its event kind
// When an event payload with an id is admitted at the source's generation
// Then one event and one run are stored and health is checked; the same id again is a duplicate
//   even with another payload and no conflict is recorded; a stale generation is superseded; a
//   stopped source admits nothing
#[test]
fn source_admission_dedupes_by_id_and_checks_generation_state_and_health() {
    let home = home();
    let document = source_definition("prices", "https://example.org/feed.json");
    let (card, _) = proposed_source(&home, &document);
    assert!(matches!(
        home.answer(&card, "approve"),
        CardAnswered::Answered(_)
    ));
    let Proposal::Proposed { card: reader, .. } = home.propose(bytes(&prices_reader())) else {
        panic!("the reader workflow was refused");
    };
    assert!(matches!(
        home.answer(&reader, "approve"),
        CardAnswered::Answered(_)
    ));

    let admitted = home
        .rt
        .block_on(home.engine.admit_source_event(
            "source.prices",
            1,
            json!({"id": "item-1", "amount": 2}),
            "item-1",
        ))
        .unwrap();
    assert_eq!(
        admitted,
        crate::SourceAdmission::Admitted { admission_id: 1 }
    );
    assert_eq!(
        home.count(
            "SELECT CAST(COUNT(*) AS TEXT) FROM event
             WHERE source_id='source.prices' AND event_id='item-1' AND kind='source.prices' AND kind_version=1"
        ),
        1
    );
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM run WHERE workflow_id='prices-reader'"),
        1
    );
    assert_eq!(
        source_health(&home),
        json!({"health": "checked", "last_error": null, "last_success": 1})
    );
    let listed = home.engine.sources().unwrap();
    assert_eq!(listed[0].last_error, None);
    assert_eq!(listed[0].last_error_at, None);

    let duplicate = home
        .rt
        .block_on(home.engine.admit_source_event(
            "source.prices",
            1,
            json!({"id": "item-1", "amount": 9}),
            "item-1",
        ))
        .unwrap();
    assert_eq!(
        duplicate,
        crate::SourceAdmission::Duplicate { admission_id: 1 }
    );
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM event WHERE source_id='source.prices'"),
        1
    );
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM event_conflict"),
        0
    );

    let stale = home
        .rt
        .block_on(home.engine.admit_source_event(
            "source.prices",
            0,
            json!({"id": "item-2", "amount": 3}),
            "item-2",
        ))
        .unwrap();
    assert_eq!(stale, crate::SourceAdmission::Superseded);
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM event WHERE source_id='source.prices'"),
        1
    );

    home.rt
        .block_on(home.engine.store.execute_batch_for_test(
            "UPDATE source SET configuration='{\"active_version\":1,\"generation\":1,\"state\":\"stopped\"}'
             WHERE id='source.prices';"
                .into(),
        ));
    let stopped = home
        .rt
        .block_on(home.engine.admit_source_event(
            "source.prices",
            1,
            json!({"id": "item-3", "amount": 4}),
            "item-3",
        ))
        .unwrap();
    assert_eq!(stopped, crate::SourceAdmission::Stopped);
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM event WHERE source_id='source.prices'"),
        1
    );
    assert_eq!(home.engine.active_source("source.prices").unwrap(), None);
}

// Given an approved source
// When a failure is recorded for a stale generation and then for the active one
// Then only the active generation's health turns could_not_check with its short reason, and the
//   active definition is readable at its generation
#[test]
fn source_health_failure_is_recorded_only_for_the_active_generation() {
    let home = home();
    let document = source_definition("prices", "https://example.org/feed.json");
    let (card, _) = proposed_source(&home, &document);
    assert!(matches!(
        home.answer(&card, "approve"),
        CardAnswered::Answered(_)
    ));
    home.rt
        .block_on(
            home.engine
                .record_source_unhealthy("source.prices", 0, "payload_invalid"),
        )
        .unwrap();
    assert_eq!(
        source_health(&home),
        json!({"health": "unknown", "last_error": null, "last_success": 0})
    );
    home.rt
        .block_on(
            home.engine
                .record_source_unhealthy("source.prices", 1, "payload_invalid"),
        )
        .unwrap();
    assert_eq!(
        source_health(&home),
        json!({"health": "could_not_check", "last_error": "payload_invalid", "last_success": 0})
    );
    let listed = home.engine.sources().unwrap();
    assert_eq!(listed[0].last_error.as_deref(), Some("payload_invalid"));
    assert_eq!(
        listed[0].last_error_at.as_deref(),
        Some("2026-12-09T09:00:00Z")
    );
    let active = home
        .engine
        .active_source("source.prices")
        .unwrap()
        .expect("an active source");
    assert_eq!(active.id, "source.prices");
    assert_eq!(active.version, 1);
    assert_eq!(active.generation, 1);
    assert_eq!(active.definition["program"], "source['body']");
}

// --- Callable workflow contract ------------------------------------------------------------

/// A workflow with a callable contract and no event subscription: a reusable workflow whose
/// steps still produce the declared `morning` output.
fn callable_definition(id: &str, allow: &[&str], pin: &[&str]) -> serde_json::Value {
    let mut value = definition(id, "dates.hour(now) < 12");
    value["subscribe"] = json!([]);
    value["callable"] = json!({
        "description": "Classe un document et renvoie sa décision.",
        "input": {
            "type": "object",
            "properties": {
                "reference": {"type": "string"},
                "lines": {"type": "array", "items": {"type": "string"}}
            },
            "required": ["reference"]
        },
        "allow": allow
    });
    if !pin.is_empty() {
        value["callable"]["pin"] = json!(pin);
    }
    value
}

fn codes_of(home: &Home, value: &serde_json::Value) -> Vec<(String, String)> {
    codes(home.propose(bytes(value)))
}

fn rolled_back_named(home: &Home, id: &str, version: u64) -> (CardItem, u64, bool) {
    match home
        .rt
        .block_on(home.engine.propose_workflow_rollback(id, version))
        .unwrap()
    {
        Proposal::Proposed {
            card,
            version,
            reused,
        } => (*card, version, reused),
        Proposal::Invalid(errors) => panic!("refused: {errors:?}"),
    }
}

// Given a callable workflow allowed to coordinator and budget, pinned only for coordinator
// When it is proposed and approved
// Then the card asks for both execute rights, activation stores one unrevoked execute grant per
//   allowed persona at version 1 and no subscription, and the two personas read different
//   visibility: coordinator pinned, budget searchable only, the same contract and outputs
#[test]
fn a_callable_contract_activates_execute_grants_and_round_trips_persona_visibility() {
    let home = home();
    let definition = callable_definition("classeur", &["coordinator", "budget"], &["coordinator"]);
    let (card, version, _) = home.proposed(bytes(&definition));
    assert_eq!(version, 1);
    let change = card.change.as_ref().expect("a rendered change");
    assert_eq!(
        change.rights_delta,
        json!({"added": ["execute:budget", "execute:coordinator"], "removed": []})
    );
    assert_eq!(
        change.definition,
        serde_json::to_string_pretty(&definition).unwrap()
    );
    let CardAnswered::Answered(approved) = home.answer(&card, "approve") else {
        panic!("not approved");
    };
    assert_eq!(approved.state, "approved");
    let workflow = home.engine.workflow("classeur").unwrap().unwrap();
    assert_eq!(workflow.item.active_version, Some(1));
    assert_eq!(workflow.item.state, "enabled");
    assert!(workflow.item.subscriptions.is_empty());
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM subscription WHERE workflow_id='classeur'"),
        0
    );
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM run WHERE workflow_id='classeur'"),
        0
    );
    assert_eq!(
        home.count(
            "SELECT CAST(COUNT(*) AS TEXT) FROM grant_right
             WHERE holder_kind='persona' AND target_kind='workflow' AND target_id='classeur'
               AND right_name='execute' AND provenance='definition' AND definition_version=1
               AND revoked_at IS NULL"
        ),
        2
    );
    let view = home
        .engine
        .workflow_callable("classeur")
        .unwrap()
        .expect("a callable contract");
    assert_eq!(view.allow, ["coordinator", "budget"]);
    assert_eq!(view.pin, ["coordinator"]);
    assert_eq!(view.effective, ["coordinator", "budget"]);
    assert_eq!(view.persona.as_deref(), Some("budget"));
    assert_eq!(
        view.description,
        "Classe un document et renvoie sa décision."
    );
    assert_eq!(view.input["required"], json!(["reference"]));

    let coordinator = home.engine.callable_workflows("coordinator").unwrap();
    let budget = home.engine.callable_workflows("budget").unwrap();
    assert_eq!(coordinator.len(), 1);
    assert_eq!(budget.len(), 1);
    assert!(coordinator[0].pinned);
    assert!(!budget[0].pinned);
    assert_eq!(
        (coordinator[0].id.as_str(), coordinator[0].version),
        ("classeur", 1)
    );
    assert_eq!(budget[0].outputs[0].name, "morning");
    assert_eq!(budget[0].outputs[0].kind, "boolean");
    assert_eq!(budget[0].description, coordinator[0].description);
    assert!(home.engine.callable_workflows("ops").unwrap().is_empty());
    assert_eq!(
        home.engine.workflow_callable("nope").unwrap(),
        None,
        "an unknown workflow has no callable contract"
    );
}

// Given a workflow linked to budget whose callable allowlist names only coordinator
// When it is approved
// Then budget holds no execute right and sees nothing in its catalogue: the linked persona is not
//   an execute right by itself
#[test]
fn a_linked_persona_is_not_an_execute_right() {
    let home = home();
    let mut definition = callable_definition("classeur", &["coordinator"], &["coordinator"]);
    definition["persona"] = json!("budget");
    let (card, ..) = home.proposed(bytes(&definition));
    home.answer(&card, "approve");
    let view = home.engine.workflow_callable("classeur").unwrap().unwrap();
    assert_eq!(view.persona.as_deref(), Some("budget"));
    assert_eq!(view.effective, ["coordinator"]);
    assert!(home.engine.callable_workflows("budget").unwrap().is_empty());
    assert_eq!(
        home.engine.callable_workflows("coordinator").unwrap().len(),
        1
    );
    assert_eq!(
        home.count(
            "SELECT CAST(COUNT(*) AS TEXT) FROM grant_right
             WHERE holder_kind='persona' AND right_name='execute' AND target_id='classeur'"
        ),
        1
    );
}

// Given callable contracts with an unknown persona, duplicates and a pin outside allow
// When each is proposed
// Then each is refused with its located diagnostic and nothing is stored
#[test]
fn a_callable_proposal_rejects_unknown_duplicate_and_inconsistent_personas() {
    let home = home();
    let cases: Vec<(serde_json::Value, &str, &str)> = vec![
        (
            callable_definition("classeur", &["ghost"], &[]),
            "unknown_callable_persona",
            "/callable/allow/0",
        ),
        (
            callable_definition("classeur", &["coordinator", "coordinator"], &[]),
            "duplicate_callable_persona",
            "/callable/allow/1",
        ),
        (
            callable_definition("classeur", &["coordinator"], &["budget"]),
            "callable_pin_not_allowed",
            "/callable/pin/0",
        ),
        (
            callable_definition("classeur", &["ghost"], &["ghost"]),
            "unknown_callable_persona",
            "/callable/pin/0",
        ),
    ];
    for (definition, code, path) in cases {
        let found = codes_of(&home, &definition);
        assert!(
            found
                .iter()
                .any(|(found_code, found_path)| found_code == code && found_path == path),
            "{code} at {path}: {found:?}"
        );
    }
    assert_eq!(home.rows(), [0, 0, 0, 0, 0]);
    // An existing card whose allowed persona the host stops serving is withdrawn as invalidated.
    let (card, ..) = home.proposed(bytes(&callable_definition(
        "classeur",
        &["coordinator"],
        &[],
    )));
    home.engine.set_personas(["budget"]);
    assert!(matches!(
        home.answer(&card, "approve"),
        CardAnswered::Invalidated(_)
    ));
    assert_eq!(home.rows(), [1, 1, 1, 0, 0]);
}

// Given an active callable workflow with coordinator and budget allowed
// When a pin-only version is proposed, then a version removing the contract, then a rollback
// Then a pin change has an empty rights delta and no visibility removed; removing the contract
//   asks to remove both execute rights; the rollback asks to restore them and restores visibility
#[test]
fn callable_pin_changes_carry_no_rights_and_removal_and_rollback_round_trip() {
    let home = home();
    let (card1, ..) = home.proposed(bytes(&callable_definition(
        "classeur",
        &["coordinator", "budget"],
        &["coordinator"],
    )));
    home.answer(&card1, "approve");

    let pin_only = callable_definition("classeur", &["coordinator", "budget"], &["budget"]);
    let (card2, version, _) = home.proposed(bytes(&pin_only));
    assert_eq!(version, 2);
    let change = card2.change.as_ref().unwrap();
    assert_eq!(change.rights_delta, json!({"added": [], "removed": []}));
    home.answer(&card2, "approve");
    let budget = home.engine.callable_workflows("budget").unwrap();
    assert_eq!(budget.len(), 1);
    assert!(budget[0].pinned, "budget became the pinned persona");
    assert!(!home.engine.callable_workflows("coordinator").unwrap()[0].pinned);
    assert_eq!(
        home.engine
            .workflow_callable("classeur")
            .unwrap()
            .unwrap()
            .effective,
        ["coordinator", "budget"]
    );

    let mut removed = definition("classeur", "dates.hour(now) < 12");
    removed["subscribe"] = json!([]);
    let (card3, version, _) = home.proposed(bytes(&removed));
    assert_eq!(version, 3);
    assert_eq!(
        card3.change.as_ref().unwrap().rights_delta,
        json!({"added": [], "removed": ["execute:budget", "execute:coordinator"]})
    );
    home.answer(&card3, "approve");
    assert_eq!(home.engine.workflow_callable("classeur").unwrap(), None);
    assert!(
        home.engine
            .callable_workflows("coordinator")
            .unwrap()
            .is_empty()
    );
    assert!(home.engine.callable_workflows("budget").unwrap().is_empty());
    // The workflow still exists, enabled, with no event subscription.
    let workflow = home.engine.workflow("classeur").unwrap().unwrap();
    assert_eq!(
        (workflow.item.active_version, workflow.item.state.as_str()),
        (Some(3), "enabled")
    );

    let (card4, version, _) = rolled_back_named(&home, "classeur", 2);
    assert_eq!(version, 4);
    assert_eq!(
        card4.change.as_ref().unwrap().rights_delta,
        json!({"added": ["execute:budget", "execute:coordinator"], "removed": []})
    );
    home.answer(&card4, "approve");
    let view = home.engine.workflow_callable("classeur").unwrap().unwrap();
    assert_eq!(view.effective, ["coordinator", "budget"]);
    assert_eq!(view.pin, ["budget"]);
}

// Given a callable workflow allowed and pinned for budget
// When the owner revokes budget's execute grant, a new version activates, and the original
//   version is proposed again
// Then budget stays absent from the catalogue even while pinned, and a rollback restores the
//   revoked grant only when the approval names it; coordinator remains effective
#[test]
fn a_callable_revocation_survives_a_new_version_and_a_rollback() {
    let home = home();
    let (card1, ..) = home.proposed(bytes(&callable_definition(
        "classeur",
        &["coordinator", "budget"],
        &["coordinator", "budget"],
    )));
    home.answer(&card1, "approve");
    home.rt.block_on(
        home.engine.store.execute_batch_for_test(
            "UPDATE grant_right SET revoked_at=1000
         WHERE holder_kind='persona' AND holder_id='budget' AND target_kind='workflow'
           AND target_id='classeur' AND right_name='execute';"
                .into(),
        ),
    );
    assert_eq!(
        home.engine
            .workflow_callable("classeur")
            .unwrap()
            .unwrap()
            .effective,
        ["coordinator"]
    );
    assert!(home.engine.callable_workflows("budget").unwrap().is_empty());
    assert!(home.engine.callable_workflows("coordinator").unwrap()[0].pinned);

    let (card2, ..) = home.proposed(bytes(&callable_definition(
        "classeur",
        &["coordinator"],
        &["coordinator"],
    )));
    home.answer(&card2, "approve");
    let (card3, version, _) = rolled_back_named(&home, "classeur", 1);
    assert_eq!(version, 3);
    assert_eq!(
        card3.change.as_ref().unwrap().rights_delta,
        json!({"added": ["execute:budget"], "removed": []})
    );
    // Approving without naming the withdrawn right grants nothing and leaves the card pending.
    assert!(matches!(
        home.answer(&card3, "approve"),
        CardAnswered::Changed(_)
    ));
    let view = home.engine.workflow_callable("classeur").unwrap().unwrap();
    assert_eq!(view.allow, ["coordinator"]);
    assert!(home.engine.callable_workflows("budget").unwrap().is_empty());
    assert!(matches!(
        home.approve_restoring(&card3),
        CardAnswered::Answered(_)
    ));
    let view = home.engine.workflow_callable("classeur").unwrap().unwrap();
    assert_eq!(view.effective, ["coordinator", "budget"]);
    assert_eq!(
        home.count(
            "SELECT CAST(COUNT(*) AS TEXT) FROM grant_right
             WHERE holder_kind='persona' AND holder_id='budget' AND target_id='classeur'
               AND right_name='execute' AND definition_version=1 AND revoked_at IS NOT NULL"
        ),
        1,
        "the older version keeps the revocation"
    );
}

// Given a callable workflow allowed and pinned for coordinator and budget
// When the owner revokes budget's execute grant, then a new version is approved that still lists
//   budget in its allowlist
// Then an approval that does not name the withdrawn right grants nothing: budget stays absent
//   from the catalogue and coordinator remains effective
#[test]
fn callable_revocation_survives_a_new_version_that_still_allows_the_persona() {
    let home = home();
    let (card1, ..) = home.proposed(bytes(&callable_definition(
        "classeur",
        &["coordinator", "budget"],
        &["coordinator", "budget"],
    )));
    home.answer(&card1, "approve");
    home.rt.block_on(
        home.engine.store.execute_batch_for_test(
            "UPDATE grant_right SET revoked_at=1000
             WHERE holder_kind='persona' AND holder_id='budget' AND target_kind='workflow'
               AND target_id='classeur' AND right_name='execute';"
                .into(),
        ),
    );
    let (card2, version, _) = home.proposed(bytes(&callable_definition(
        "classeur",
        &["coordinator", "budget"],
        &["coordinator"],
    )));
    assert_eq!(version, 2);
    assert!(matches!(
        home.answer(&card2, "approve"),
        CardAnswered::Changed(_)
    ));
    let view = home.engine.workflow_callable("classeur").unwrap().unwrap();
    assert_eq!(view.effective, ["coordinator"]);
    assert!(
        home.engine.callable_workflows("budget").unwrap().is_empty(),
        "a new version listing a revoked persona must not restore its right unseen"
    );
}

// Given a pending callable modification card
// When another version becomes active before the answer, then when a stored proposed version is
//   altered before the answer
// Then the first is withdrawn as stale_base and the second as invalidated, activating nothing
#[test]
fn a_callable_card_is_withdrawn_when_its_base_moves_or_its_stored_version_is_altered() {
    let home = home();
    let (card1, ..) = home.proposed(bytes(&callable_definition(
        "classeur",
        &["coordinator"],
        &[],
    )));
    home.answer(&card1, "approve");
    let (pending, version, _) = home.proposed(bytes(&callable_definition(
        "classeur",
        &["coordinator", "budget"],
        &[],
    )));
    assert_eq!(version, 2);
    home.rt.block_on(
        home.engine.store.execute_batch_for_test(
            "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition) VALUES ('workflow','classeur',9,'h9','{}');
         UPDATE workflow SET active_version=9 WHERE id='classeur';"
                .into(),
        ),
    );
    let CardAnswered::StaleBase(after) = home.answer(&pending, "approve") else {
        panic!("not stale");
    };
    assert_eq!(after.withdrawal.as_deref(), Some("stale_base"));
    assert!(!home.applied(&pending.id));

    home.rt.block_on(
        home.engine.store.execute_batch_for_test(
            "UPDATE workflow SET active_version=1 WHERE id='classeur';
         DELETE FROM definition_version WHERE target_id='classeur' AND version=9;"
                .into(),
        ),
    );
    let (pending, version, _) = home.proposed(bytes(&callable_definition(
        "classeur",
        &["coordinator", "budget"],
        &[],
    )));
    assert_eq!(version, 3);
    home.rt.block_on(
        home.engine.store.execute_batch_for_test(
            "UPDATE definition_version SET definition='{\"tampered\":true}'
         WHERE target_kind='workflow' AND target_id='classeur' AND version=3;"
                .into(),
        ),
    );
    let CardAnswered::Invalidated(after) = home.answer(&pending, "approve") else {
        panic!("not invalidated");
    };
    assert_eq!(after.withdrawal.as_deref(), Some("invalidated"));
    assert!(!home.applied(&pending.id));
    assert_eq!(
        home.count("SELECT CAST(active_version AS TEXT) FROM workflow WHERE id='classeur'"),
        1
    );
    assert_eq!(
        home.count(
            "SELECT CAST(COUNT(*) AS TEXT) FROM grant_right
             WHERE holder_kind='persona' AND right_name='execute' AND target_id='classeur'
               AND revoked_at IS NULL"
        ),
        1,
        "only version 1's coordinator grant exists"
    );
}

// Given an event-only definition as stored before the callable contract existed
// When it is proposed and approved
// Then its canonical hash, empty rights delta and single subscription are unchanged
#[test]
fn an_event_only_definition_keeps_its_hash_rights_and_behavior() {
    let home = home();
    let (card, ..) = home.proposed(bytes(&definition("matin", "dates.hour(now) < 12")));
    let change = card.change.as_ref().expect("a rendered change");
    assert_eq!(
        change.proposed_hash,
        "b07dc267d8dad58caedd526744506d84a24c3172342f9c9b5fb1b75708d53f52"
    );
    assert_eq!(change.rights_delta, json!({"added": [], "removed": []}));
    home.answer(&card, "approve");
    let workflow = home.engine.workflow("matin").unwrap().unwrap();
    assert_eq!(workflow.item.subscriptions.len(), 1);
    assert_eq!(home.engine.workflow_callable("matin").unwrap(), None);
    assert_eq!(
        home.count(
            "SELECT CAST(COUNT(*) AS TEXT) FROM grant_right
             WHERE target_kind='workflow' AND right_name='execute'"
        ),
        0
    );
}

// Given an approved source whose one reader the owner retired
// When the source admits an event, then the owner brings the reader back
// Then the event is stored without a run and none is made up for it afterwards
#[test]
fn a_source_event_starts_no_run_of_a_retired_workflow_and_is_not_replayed() {
    use crate::engine::{WorkflowRetirementAction as Action, WorkflowRetirementOutcome};
    use assistant_api::web::WorkflowRetirementRequest;

    let home = home();
    let document = source_definition("prices", "https://example.org/feed.json");
    let (card, _) = proposed_source(&home, &document);
    home.answer(&card, "approve");
    let Proposal::Proposed { card: reader, .. } = home.propose(bytes(&prices_reader())) else {
        panic!("the reader workflow was refused");
    };
    home.answer(&reader, "approve");
    let act = |action, state: &str| {
        home.rt
            .block_on(home.engine.apply_workflow_retirement(
                "prices-reader",
                action,
                WorkflowRetirementRequest {
                    state: state.into(),
                    active_version: Some(1),
                },
            ))
            .unwrap()
    };
    assert_eq!(
        act(Action::Retire, "enabled"),
        WorkflowRetirementOutcome::Applied("disabled".into())
    );
    home.rt
        .block_on(home.engine.admit_source_event(
            "source.prices",
            1,
            json!({"id": "item-1", "amount": 2}),
            "item-1",
        ))
        .unwrap();
    act(Action::Restore, "disabled");
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM event WHERE source_id='source.prices'"),
        1
    );
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM run WHERE workflow_id='prices-reader'"),
        0
    );
}
