use crate::cards::Surface;
use crate::store::simulation::{
    MAX_REPLAY_INPUTS, ReplayInputSnapshot, ReplayInputUnavailable, ReplaySnapshotOutcome,
};
use crate::test_support::clock::ControlledClock;
use crate::{CardAnswered, Engine, EngineError, Proposal};
use assistant_api::web::{CardItem, RunItem, RunQuery};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 2026-12-09 10:00 in Paris (UTC+1), outside quiet hours: a card expires one hour later.
fn morning() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_796_806_800)
}

const MORNING_MS: i64 = 1_796_806_800_000;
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

/// An engine with two approved event kinds, `demo.reading@1` and `demo.other@1`.
fn home() -> Home {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine =
        Engine::open_with_clock(dir.path().join("engine.db"), Arc::new(clock.clone())).unwrap();
    engine.set_personas(["coordinator", "budget"]);
    let rt = runtime();
    rt.block_on(
        engine.store.execute_batch_for_test(
            "INSERT INTO source(id,kind) VALUES ('test','test');
         INSERT INTO definition_version VALUES
           ('event_kind','demo.reading',1,'kind','{}'),
           ('event_kind','demo.other',1,'kind','{}');"
                .into(),
        ),
    );
    Home {
        _dir: dir,
        engine,
        clock,
        rt,
    }
}

fn definition(id: &str, expression: &str) -> Value {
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

fn subscribed(id: &str, expression: &str, event: &str) -> Value {
    let mut value = definition(id, expression);
    value["subscribe"] = json!([{"event": event}]);
    value
}

fn source_definition(id: &str, url: &str) -> Value {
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
                "properties": {"id": {"type": "string"}, "amount": {"type": "number"}},
                "required": ["id"]
            },
            "id_field": "id"
        }
    })
}

fn bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

impl Home {
    fn propose(&self, value: &Value) -> Proposal {
        self.rt
            .block_on(self.engine.propose_workflow(bytes(value)))
            .unwrap()
    }

    fn proposed(&self, value: &Value) -> CardItem {
        match self.propose(value) {
            Proposal::Proposed { card, .. } => *card,
            Proposal::Invalid(errors) => panic!("refused: {errors:?}"),
        }
    }

    fn proposed_source(&self, value: &Value) -> CardItem {
        match self
            .rt
            .block_on(self.engine.propose_source(bytes(value)))
            .unwrap()
        {
            Proposal::Proposed { card, .. } => *card,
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

    fn activate(&self, value: &Value) {
        let card = self.proposed(value);
        match self.answer(&card, "approve") {
            CardAnswered::Answered(_) => {}
            other => panic!("not approved: {other:?}"),
        }
    }

    fn snapshot(&self, card: &CardItem, limit: u32) -> ReplaySnapshotOutcome {
        self.engine
            .replay_input_snapshot(&card.id, &card.binding, limit)
            .unwrap()
    }

    fn execute(&self, sql: String) {
        self.rt
            .block_on(self.engine.store.execute_batch_for_test(sql));
    }

    fn count(&self, sql: &'static str) -> i64 {
        self.engine
            .store
            .text_for_test(sql)
            .unwrap()
            .parse()
            .unwrap()
    }

    fn text(&self, sql: String) -> Option<String> {
        let sql: &'static str = Box::leak(sql.into_boxed_str());
        self.engine.store.text_for_test(sql)
    }

    fn runs(&self, workflow: &str) -> Vec<RunItem> {
        self.engine
            .runs(&RunQuery {
                workflow: Some(workflow.into()),
                ..RunQuery::default()
            })
            .unwrap()
            .items
    }

    fn admit(
        &self,
        event_id: &str,
        kind: &str,
        occurred: &str,
        payload: &Value,
        workflows: &[(&str, i64)],
    ) -> i64 {
        self.admit_with(event_id, kind, occurred, payload, None, workflows)
    }

    /// Insert one admitted event with its stored content digest and one run per `(workflow,
    /// definition_version)` it routed to, with the next admission sequence and id.
    fn admit_with(
        &self,
        event_id: &str,
        kind: &str,
        occurred: &str,
        payload: &Value,
        evidence: Option<Option<&str>>,
        workflows: &[(&str, i64)],
    ) -> i64 {
        let (name, version) = kind.rsplit_once('@').expect("kind@version");
        let version: i64 = version.parse().unwrap();
        let mut envelope = serde_json::Map::new();
        envelope.insert("id".into(), json!(event_id));
        envelope.insert("kind".into(), json!(kind));
        envelope.insert("occurred".into(), json!(occurred));
        envelope.insert("payload".into(), payload.clone());
        match evidence {
            None => {}
            Some(None) => {
                envelope.insert("evidence".into(), Value::Null);
            }
            Some(Some(text)) => {
                envelope.insert("evidence".into(), json!(text));
            }
        }
        let event_bytes = serde_json::to_vec(&Value::Object(envelope)).unwrap();
        let (_, canonical) = assistant_core::input::parse(&event_bytes).unwrap();
        let hash: String = canonical
            .sha256
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let seq: i64 =
            self.count("SELECT CAST(COALESCE(MAX(admission_id),0)+1 AS TEXT) FROM event");
        let payload_text = serde_json::to_string(payload).unwrap();
        let evidence_sql = match evidence {
            Some(Some(text)) => quote(text),
            _ => "NULL".into(),
        };
        let mut sql = format!(
            "INSERT INTO event (admission_id,source_id,event_id,kind,kind_version,trust,occurred,\
             received,admission_sequence,content_hash,payload,evidence) \
             VALUES ({seq},'test',{},{},{version},'external',{},{MORNING_MS},{seq},{},{},{evidence_sql});",
            quote(event_id),
            quote(name),
            quote(occurred),
            quote(&hash),
            quote(&payload_text),
        );
        for (workflow, definition_version) in workflows {
            sql.push_str(&format!(
                "INSERT INTO run(id,event_admission_id,workflow_id,definition_version,state,\
                 admission_sequence,remaining_allowance_ms) \
                 VALUES ({},{seq},{},{definition_version},'queued',{seq},60000);",
                quote(&format!("event:{seq}:{workflow}")),
                quote(workflow),
            ));
        }
        self.execute(sql);
        seq
    }
}

fn ready(outcome: ReplaySnapshotOutcome) -> ReplayInputSnapshot {
    match outcome {
        ReplaySnapshotOutcome::Ready(snapshot) => *snapshot,
        other => panic!("not ready: {other:?}"),
    }
}

// Given a pending workflow modification, four recent events routed to that workflow
// When the owner asks for a snapshot with a smaller limit, then a larger one
// Then the snapshot names the exact base, proposed version and hash, keeps the snapshot time,
//   returns the most recent inputs in ascending admission order with exact event times and stored
//   payloads, says when history was truncated, and leaves the card and runs unchanged
#[test]
fn simulation_snapshot_loads_recent_routed_inputs_in_admission_order() {
    let home = home();
    home.activate(&definition("matin", "dates.hour(now) < 12"));
    let active = home.engine.workflow("matin").unwrap().unwrap();
    let base_hash = active.definition_hash.unwrap();
    let card = home.proposed(&definition("matin", "dates.hour(now) < 11"));
    let change = card.change.clone().expect("a rendered change");
    let card_before = home.engine.card(&card.id).unwrap().unwrap();
    let routed = [("matin", 1)];
    let first = home.admit(
        "e1",
        "demo.reading@1",
        "2026-12-09T09:00:00+01:00",
        &json!({"kwh": 1}),
        &routed,
    );
    let second = home.admit_with(
        "e2",
        "demo.reading@1",
        "2026-12-09T08:10:00Z",
        &json!({"kwh": 2}),
        Some(None),
        &routed,
    );
    let third = home.admit_with(
        "e3",
        "demo.reading@1",
        "2026-12-09T09:20:00.250+01:00",
        &json!({"kwh": 3}),
        Some(Some("reference")),
        &routed,
    );
    let fourth = home.admit(
        "e4",
        "demo.reading@1",
        "2026-12-09T09:30:59+01:00",
        &json!({"kwh": 4}),
        &routed,
    );
    let runs_before = home.runs("matin");

    let recent = ready(home.snapshot(&card, 2));
    assert_eq!(recent.workflow_id, "matin");
    assert_eq!(
        (recent.base_version, recent.base_hash.as_str()),
        (1, base_hash.as_str())
    );
    assert_eq!(
        (recent.proposed_version, recent.proposed_hash.as_str()),
        (2, change.proposed_hash.as_str())
    );
    assert_eq!(
        recent.definition["steps"][0]["output"]["morning"],
        json!("dates.hour(now) < 11")
    );
    assert_eq!(recent.snapshot_ms, MORNING_MS);
    assert!(recent.truncated);
    assert_eq!(
        recent
            .inputs
            .iter()
            .map(|input| (
                input.admission_id,
                input.admission_sequence,
                input.occurred.as_str()
            ))
            .collect::<Vec<_>>(),
        [
            (third, third, "2026-12-09T09:20:00.250+01:00"),
            (fourth, fourth, "2026-12-09T09:30:59+01:00"),
        ]
    );
    assert_eq!(
        recent
            .inputs
            .iter()
            .map(|input| (
                &input.source_id,
                input.event_id.as_str(),
                input.kind.as_str(),
                input.kind_version,
                &input.payload
            ))
            .collect::<Vec<_>>(),
        [
            (
                &"test".to_owned(),
                "e3",
                "demo.reading",
                1,
                &json!({"kwh": 3})
            ),
            (
                &"test".to_owned(),
                "e4",
                "demo.reading",
                1,
                &json!({"kwh": 4})
            ),
        ]
    );

    let all = ready(home.snapshot(&card, 10));
    assert!(!all.truncated);
    assert_eq!(
        all.inputs
            .iter()
            .map(|input| (input.admission_id, input.occurred.as_str()))
            .collect::<Vec<_>>(),
        [
            (first, "2026-12-09T09:00:00+01:00"),
            (second, "2026-12-09T08:10:00Z"),
            (third, "2026-12-09T09:20:00.250+01:00"),
            (fourth, "2026-12-09T09:30:59+01:00"),
        ]
    );
    assert_eq!(all.inputs[1].payload, json!({"kwh": 2}));
    assert_eq!(home.engine.card(&card.id).unwrap().unwrap(), card_before);
    assert_eq!(home.runs("matin"), runs_before);
}

// Given two workflows subscribed to the same event kind, and a pending modification of one that
//   subscribes to another kind
// When each pending modification snapshots its inputs
// Then only events routed to that exact workflow and matching that candidate's subscriptions
//   are loaded, never another workflow's event or an unrouted event of the same kind
#[test]
fn simulation_snapshot_filters_by_workflow_and_candidate_subscriptions() {
    let home = home();
    home.activate(&definition("matin", "dates.hour(now) < 12"));
    home.activate(&definition("soir", "dates.hour(now) < 13"));
    home.activate(&definition("aube", "dates.hour(now) < 10"));
    let matin_card = home.proposed(&subscribed("matin", "dates.hour(now) < 11", "demo.other@1"));
    let soir_card = home.proposed(&definition("soir", "dates.hour(now) < 14"));
    let aube_card = home.proposed(&subscribed("aube", "dates.hour(now) < 9", "demo.other@1"));

    let old_matin = home.admit(
        "old-matin",
        "demo.reading@1",
        "2026-12-09T09:00:00+01:00",
        &json!({"n": 1}),
        &[("matin", 1)],
    );
    let old_soir = home.admit(
        "old-soir",
        "demo.reading@1",
        "2026-12-09T09:01:00+01:00",
        &json!({"n": 2}),
        &[("soir", 1)],
    );
    let new_matin = home.admit(
        "new-matin",
        "demo.other@1",
        "2026-12-09T09:02:00+01:00",
        &json!({"n": 3}),
        &[("matin", 1)],
    );
    let new_soir = home.admit(
        "new-soir",
        "demo.other@1",
        "2026-12-09T09:03:00+01:00",
        &json!({"n": 4}),
        &[("soir", 1)],
    );
    let shared = home.admit(
        "shared",
        "demo.other@1",
        "2026-12-09T09:04:00+01:00",
        &json!({"n": 5}),
        &[("matin", 1), ("soir", 1)],
    );
    let unrouted = home.admit(
        "unrouted",
        "demo.other@1",
        "2026-12-09T09:05:00+01:00",
        &json!({"n": 6}),
        &[],
    );

    let matin = ready(home.snapshot(&matin_card, 10));
    assert_eq!(
        matin
            .inputs
            .iter()
            .map(|input| input.admission_id)
            .collect::<Vec<_>>(),
        [new_matin, shared]
    );
    let soir = ready(home.snapshot(&soir_card, 10));
    assert_eq!(
        soir.inputs
            .iter()
            .map(|input| input.admission_id)
            .collect::<Vec<_>>(),
        [old_soir]
    );
    let aube = ready(home.snapshot(&aube_card, 10));
    assert_eq!(aube.workflow_id, "aube");
    assert!(aube.inputs.is_empty());
    assert!(!aube.truncated);
    assert_ne!(old_matin, new_soir);
    assert_ne!(unrouted, shared);
}

// Given a pending modification whose workflow gained another active version
// When its replay snapshot is requested
// Then the snapshot is refused as stale and the card, its deadline and its runs are untouched
#[test]
fn simulation_snapshot_refuses_a_moved_base_without_changing_cards_or_runs() {
    let home = home();
    home.activate(&definition("matin", "dates.hour(now) < 12"));
    let card = home.proposed(&definition("matin", "dates.hour(now) < 11"));
    home.admit(
        "e1",
        "demo.reading@1",
        "2026-12-09T09:00:00+01:00",
        &json!({"kwh": 1}),
        &[("matin", 1)],
    );
    home.execute(
        "INSERT INTO definition_version VALUES ('workflow','matin',3,'h3','{}');
         UPDATE workflow SET active_version=3 WHERE id='matin';"
            .into(),
    );
    let card_before = home.engine.card(&card.id).unwrap().unwrap();
    let runs_before = home.runs("matin");
    let rows_before = [
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM definition_version"),
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM definition_change"),
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM card"),
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM run"),
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM event"),
    ];

    assert_eq!(home.snapshot(&card, 10), ReplaySnapshotOutcome::StaleBase);
    assert_eq!(home.engine.card(&card.id).unwrap().unwrap(), card_before);
    assert_eq!(card_before.state, "pending");
    assert_eq!(home.runs("matin"), runs_before);
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM definition_version"),
        rows_before[0]
    );
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM definition_change"),
        rows_before[1]
    );
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM card"),
        rows_before[2]
    );
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM run"),
        rows_before[3]
    );
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM event"),
        rows_before[4]
    );
    assert_eq!(
        home.text("SELECT CAST(active_version AS TEXT) FROM workflow WHERE id='matin'".into()),
        Some("3".into())
    );
}

// Given a pending modification whose stored proposed version no longer hashes to its card
// When its replay snapshot is requested
// Then the snapshot is refused as invalidated and leaves the card and runs unchanged
#[test]
fn simulation_snapshot_refuses_an_altered_proposed_version() {
    let home = home();
    home.activate(&definition("matin", "dates.hour(now) < 12"));
    let card = home.proposed(&definition("matin", "dates.hour(now) < 11"));
    home.admit(
        "e1",
        "demo.reading@1",
        "2026-12-09T09:00:00+01:00",
        &json!({"kwh": 1}),
        &[("matin", 1)],
    );
    home.execute(
        "UPDATE definition_version SET definition=replace(definition,'< 11','< 10')
         WHERE target_kind='workflow' AND target_id='matin' AND version=2;"
            .into(),
    );
    let card_before = home.engine.card(&card.id).unwrap().unwrap();
    let runs_before = home.runs("matin");

    assert_eq!(home.snapshot(&card, 10), ReplaySnapshotOutcome::Invalidated);
    assert_eq!(home.engine.card(&card.id).unwrap().unwrap(), card_before);
    assert_eq!(card_before.state, "pending");
    assert_eq!(home.runs("matin"), runs_before);
    assert_eq!(
        home.text(format!(
            "SELECT CAST(applied_at IS NOT NULL AS TEXT) FROM card WHERE id='{}'",
            card.id
        )),
        Some("0".into())
    );
}

// Given a pending modification card past its deadline
// When its replay snapshot is requested
// Then it is refused as expired, the card is still pending with the same deadline (never
//   expired by the read), and nothing else changed
#[test]
fn simulation_snapshot_refuses_an_expired_pending_card_without_expiring_it() {
    let home = home();
    home.activate(&definition("matin", "dates.hour(now) < 12"));
    let card = home.proposed(&definition("matin", "dates.hour(now) < 11"));
    home.clock.advance(HOUR + Duration::from_secs(1));
    let card_before = home.engine.card(&card.id).unwrap().unwrap();
    let counts_before = [
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM card WHERE state='pending'"),
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM card WHERE state='expired'"),
    ];

    assert_eq!(home.snapshot(&card, 10), ReplaySnapshotOutcome::Expired);
    let after = home.engine.card(&card.id).unwrap().unwrap();
    assert_eq!(after, card_before);
    assert_eq!(
        (after.state.as_str(), after.answered_at.as_deref()),
        ("pending", None)
    );
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM card WHERE state='pending'"),
        counts_before[0]
    );
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM card WHERE state='expired'"),
        counts_before[1]
    );
}

// Given a selected event whose retained payload was purged, changed, or whose event time is
//   unreadable
// When the replay snapshot is requested
// Then it is refused with that admission id and explicit reason, never replaying a changed or
//   missing input, and leaves the card and runs unchanged
#[test]
fn simulation_snapshot_reports_changed_or_missing_inputs() {
    let cases = [
        (
            "UPDATE event SET payload=NULL",
            ReplayInputUnavailable::MissingPayload,
        ),
        (
            "UPDATE event SET payload='{\"kwh\":99}'",
            ReplayInputUnavailable::ChangedContent,
        ),
        (
            "UPDATE event SET occurred='2026-12-09T09:05:00+01:00'",
            ReplayInputUnavailable::ChangedContent,
        ),
        (
            "UPDATE event SET occurred='not-a-date'",
            ReplayInputUnavailable::InvalidEventTime,
        ),
    ];
    for (mutation, reason) in cases {
        let home = home();
        home.activate(&definition("matin", "dates.hour(now) < 12"));
        let card = home.proposed(&definition("matin", "dates.hour(now) < 11"));
        let admission_id = home.admit(
            "e1",
            "demo.reading@1",
            "2026-12-09T09:00:00+01:00",
            &json!({"kwh": 1}),
            &[("matin", 1)],
        );
        home.execute(format!("{mutation} WHERE admission_id={admission_id};"));
        let card_before = home.engine.card(&card.id).unwrap().unwrap();
        let runs_before = home.runs("matin");

        assert_eq!(
            home.snapshot(&card, 10),
            ReplaySnapshotOutcome::InputUnavailable {
                admission_id,
                reason,
            },
            "{mutation}"
        );
        assert_eq!(home.engine.card(&card.id).unwrap().unwrap(), card_before);
        assert_eq!(home.runs("matin"), runs_before);
    }
}

// Given no card, a wrong binding, a creation card, a source change card, a step card, and an
//   answered modification
// When each replay snapshot is requested
// Then each is refused with its own reason and every card and run stays as it was
#[test]
fn simulation_snapshot_refuses_wrong_binding_creation_source_and_answered_cards() {
    let home = home();
    home.activate(&definition("matin", "dates.hour(now) < 12"));
    let card = home.proposed(&definition("matin", "dates.hour(now) < 11"));
    let creation = home.proposed(&definition("autre", "dates.hour(now) < 12"));
    let source = home.proposed_source(&source_definition(
        "prices",
        "https://example.invalid/prices",
    ));
    let admission_id = home.admit(
        "e1",
        "demo.reading@1",
        "2026-12-09T09:00:00+01:00",
        &json!({"kwh": 1}),
        &[("matin", 1)],
    );
    let run_id = format!("event:{admission_id}:matin");
    home.execute(format!(
        "INSERT INTO card(id,request_id,run_id,node_id,iteration,binding,request,options,urgent,state,created_at,expires_at)
         VALUES ('step','req-step',{},'n',0,{},'{{}}','[\"go\"]',0,'pending',{MORNING_MS},{});",
        quote(&run_id),
        quote(&"0".repeat(64)),
        MORNING_MS + 3_600_000,
    ));

    let missing = home
        .engine
        .replay_input_snapshot("missing", &card.binding, 10)
        .unwrap();
    assert_eq!(missing, ReplaySnapshotOutcome::MissingCard);
    let wrong = home
        .engine
        .replay_input_snapshot(&card.id, &"0".repeat(64), 10)
        .unwrap();
    assert_eq!(wrong, ReplaySnapshotOutcome::Changed);
    assert_eq!(
        home.snapshot(&creation, 10),
        ReplaySnapshotOutcome::NotModification
    );
    assert_eq!(
        home.snapshot(&source, 10),
        ReplaySnapshotOutcome::NotWorkflowChange
    );
    let step = home
        .engine
        .replay_input_snapshot("step", &"0".repeat(64), 10)
        .unwrap();
    assert_eq!(step, ReplaySnapshotOutcome::NotChangeCard);

    let card_before = home.engine.card(&card.id).unwrap().unwrap();
    let CardAnswered::Answered(refused) = home.answer(&card, "refuse") else {
        panic!("not answered");
    };
    assert_eq!(refused.state, "refused");
    assert_eq!(
        home.snapshot(&card, 10),
        ReplaySnapshotOutcome::NotPending {
            state: "refused".into(),
        }
    );
    assert_eq!(
        home.engine.card(&card.id).unwrap().unwrap().state,
        "refused"
    );
    assert_eq!(
        home.engine.card(&creation.id).unwrap().unwrap().state,
        "pending"
    );
    assert_eq!(
        home.engine.card(&source.id).unwrap().unwrap().state,
        "pending"
    );
    assert_eq!(home.engine.card("step").unwrap().unwrap().state, "pending");
    assert_eq!(card_before.state, "pending");
}

// Given a limit outside the supported bound
// When a snapshot is requested
// Then it is refused as an invalid query naming the limit, before reading any card
#[test]
fn simulation_snapshot_rejects_an_unbounded_or_zero_limit() {
    let home = home();
    for limit in [0, MAX_REPLAY_INPUTS + 1] {
        let error = home
            .engine
            .replay_input_snapshot("any", "binding", limit)
            .unwrap_err();
        let EngineError::Invalid(diagnostics) = error else {
            panic!("not invalid: {error:?}");
        };
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].path, "limit");
    }
}
