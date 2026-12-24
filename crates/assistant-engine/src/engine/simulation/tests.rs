use crate::cards::Surface;
use crate::engine::simulation::{
    ReplayEventOutcome, ReplayInputUnavailable as ReplayOutcomeInputUnavailable, ReplayOutcome,
    ReplayPartialReason, ReplayReport, ReplayTaskEffectKind,
};
use crate::ports::actuator::{Actuator, ActuatorFuture, EffectClass, EffectOutcome};
use crate::ports::agents::{AgentFailure, AgentFuture, AgentRequest, PersonaAgents};
use crate::ports::tools::{PersonaTools, ToolAnswer, ToolDescription, ToolFailure, ToolRequest};
use crate::store::seen::SeenMode;
use crate::store::simulation::{
    MAX_REPLAY_INPUTS, ReplayInputSnapshot, ReplayInputUnavailable, ReplaySnapshotOutcome,
};
use crate::test_support::clock::ControlledClock;
use crate::test_support::ports::{ScriptedModels, ScriptedTransforms};
use crate::{
    CardAnswered, Engine, EngineError, NewTask, NoteRun, NoteSubmitted, Permit, Proposal,
    WebhookEvent, WebhookProvisioned,
};
use assistant_api::web::{CardItem, CardQuery, RunItem, RunQuery, TaskItem, TaskQuery};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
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

    fn replay(&self, card: &CardItem, limit: u32) -> ReplayOutcome {
        self.rt
            .block_on(
                self.engine
                    .replay_pending_modification(&card.id, &card.binding, limit),
            )
            .unwrap()
    }

    fn install_note(&self) {
        self.rt.block_on(self.engine.install_owner_note()).unwrap();
    }

    fn run_note(&self, workflow: &str, reference: &str, text: &str) -> NoteRun {
        self.run_note_items(workflow, reference, text, None)
    }

    fn run_note_items(
        &self,
        workflow: &str,
        reference: &str,
        text: &str,
        items: Option<Vec<String>>,
    ) -> NoteRun {
        match self
            .rt
            .block_on(self.engine.run_owner_note(workflow, reference, text, items))
            .unwrap()
        {
            NoteSubmitted::Started(run) => run,
            other => panic!("not started: {other:?}"),
        }
    }

    fn owner_task(&self, title: &str) -> String {
        self.rt
            .block_on(self.engine.create_owner_task(
                NewTask {
                    title: title.into(),
                    description: "unrelated".into(),
                    category: "memo".into(),
                    due_at: None,
                    assignee: "owner".into(),
                    result_request: false,
                },
                morning(),
            ))
            .unwrap()
            .item
            .id
    }

    fn tasks(&self) -> Vec<TaskItem> {
        self.engine.tasks(&TaskQuery::default()).unwrap().items
    }

    /// The live rows a preview must leave untouched: cards, the workflow's runs, tasks and the
    /// relevant table counts.
    fn live(&self, workflow: &str) -> (Vec<CardItem>, Vec<RunItem>, Vec<TaskItem>, [i64; 6]) {
        (
            self.engine.cards(&CardQuery::default()).unwrap().items,
            self.runs(workflow),
            self.tasks(),
            [
                self.count("SELECT CAST(COUNT(*) AS TEXT) FROM event"),
                self.count("SELECT CAST(COUNT(*) AS TEXT) FROM run"),
                self.count("SELECT CAST(COUNT(*) AS TEXT) FROM task"),
                self.count("SELECT CAST(COUNT(*) AS TEXT) FROM card"),
                self.count("SELECT CAST(COUNT(*) AS TEXT) FROM seen_key"),
                self.count("SELECT CAST(COUNT(*) AS TEXT) FROM output"),
            ],
        )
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

// --- Private replay execution -------------------------------------------------------------

fn workflow_with(id: &str, subscribe: Value, outputs: Value, steps: Value) -> Value {
    json!({
        "lang": 1,
        "kind": "workflow",
        "id": id,
        "persona": "budget",
        "mode": "parallel",
        "sensitivity": "private",
        "inputs": [],
        "subscribe": subscribe,
        "limits": {"allowance_s": 60},
        "outputs": outputs,
        "steps": steps
    })
}

fn note_workflow(id: &str, outputs: Value, steps: Value) -> Value {
    workflow_with(id, json!([{"event": "owner.note@1"}]), outputs, steps)
}

fn preview(outcome: ReplayOutcome) -> ReplayReport {
    match outcome {
        ReplayOutcome::Preview(report) => *report,
        other => panic!("not a preview: {other:?}"),
    }
}

/// A workflow that only writes the note's text as an output, for establishing live history.
fn note_echo(id: &str) -> Value {
    note_workflow(
        id,
        json!({"text": {"type": "string"}}),
        json!([{"id": "emit", "output": {"text": "event.payload.text"}}]),
    )
}

/// A pending closing workflow: find the waiting task for the note's text, close it, or create
/// one; the `route` output says which path ran.
fn note_close_workflow(id: &str) -> Value {
    note_workflow(
        id,
        json!({"route": {"type": "string"}}),
        json!([{"id": "match", "find_tasks": {
            "category": "'factures'",
            "waiting_for": {"reference": "event.payload.text"},
            "none": [
                {"id": "create", "task": {"create": {
                    "assignee": "owner", "title": "event.payload.text", "category": "factures",
                    "data": {}, "waiting_for": {"reference": "event.payload.text"}
                }}},
                {"id": "created_out", "output": {"route": "'created'"}}
            ],
            "one": [
                {"id": "close", "task": {
                    "update": "match.task_id", "state": "'done'",
                    "revision": "match.revision", "result": "'closed'"
                }},
                {"id": "closed_out", "output": {"route": "'closed'"}}
            ],
            "several": [{"id": "several_out", "output": {"route": "'several'"}}]
        }}]),
    )
}

// Given an active note workflow and two retained events, and a pending modification that creates
//   a waiting task when none matches and closes it when one does
// When the modification is previewed over the two events
// Then the second event sees the first event's simulated waiting task (create then close), in
//   ascending admission order with each event's retained time, and the live cards, runs, tasks
//   and counts are unchanged
#[test]
fn simulation_replay_two_events_see_sequential_private_writes() {
    let home = home();
    home.install_note();
    home.activate(&note_echo("matin"));
    let first_live = home.run_note("matin", "R-1", "invoice-1");
    assert_eq!(first_live.state.as_deref(), Some("succeeded"));
    home.clock.advance(Duration::from_secs(60));
    let second_live = home.run_note("matin", "R-2", "invoice-1");
    assert_eq!(second_live.state.as_deref(), Some("succeeded"));
    let active = home.engine.workflow("matin").unwrap().unwrap();
    let base_hash = active.definition_hash.unwrap();
    let card = home.proposed(&note_close_workflow("matin"));
    let proposed_hash = card.change.as_ref().unwrap().proposed_hash.clone();
    let before = home.live("matin");

    let report = preview(home.replay(&card, 10));
    assert_eq!(
        (report.card_id.as_str(), report.binding.as_str()),
        (card.id.as_str(), card.binding.as_str())
    );
    assert_eq!(report.workflow_id, "matin");
    assert_eq!(
        (report.base_version, report.base_hash.as_str()),
        (1, base_hash.as_str())
    );
    assert_eq!(
        (report.proposed_version, report.proposed_hash.as_str()),
        (2, proposed_hash.as_str())
    );
    assert_eq!(
        report.snapshot_ms,
        morning().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64 + 60_000
    );
    assert_eq!(report.events.len(), 2);
    assert!(!report.partial);
    assert!(!report.truncated);
    assert_eq!(
        report
            .events
            .iter()
            .map(|event| (
                event.admission_id,
                event.kind.as_str(),
                event.kind_version,
                event.occurred.as_str(),
                &event.outcome,
            ))
            .collect::<Vec<_>>(),
        [
            (
                first_live.admission_id,
                "owner.note",
                1,
                "2026-12-09T09:00:00Z",
                &ReplayEventOutcome::Completed
            ),
            (
                second_live.admission_id,
                "owner.note",
                1,
                "2026-12-09T09:01:00Z",
                &ReplayEventOutcome::Completed
            ),
        ]
    );
    let first_created = report.events[0]
        .tasks
        .iter()
        .find(|effect| effect.action == ReplayTaskEffectKind::Created)
        .expect("the first event creates the waiting task")
        .clone();
    assert_eq!(first_created.state, "waiting");
    assert!(
        report.events[0]
            .outputs
            .iter()
            .any(|output| { output.name == "route" && output.value == Some(json!("created")) })
    );
    let closed = report.events[1]
        .tasks
        .iter()
        .find(|effect| effect.action == ReplayTaskEffectKind::Updated)
        .expect("the second event closes the first event's task")
        .clone();
    assert_eq!(
        (closed.id.as_str(), closed.state.as_str()),
        (first_created.id.as_str(), "done")
    );
    assert!(
        report.events[1]
            .outputs
            .iter()
            .any(|output| { output.name == "route" && output.value == Some(json!("closed")) })
    );
    assert!(!format!("{report:?}").contains("invoice-1"));
    let recent = preview(home.replay(&card, 1));
    assert_eq!(recent.events.len(), 1);
    assert_eq!(recent.events[0].admission_id, second_live.admission_id);
    assert!(recent.history_truncated);
    assert!(!recent.truncated);
    assert_eq!(home.live("matin"), before);
}

// Given a live waiting task and a live seen key, and a pending closing workflow for that same
//   note text
// When the modification is previewed
// Then it finds both copied entries, closes the private copy and reports the seen check as true,
//   while the live task remains waiting at its revision with its waiting index and seen key
#[test]
fn simulation_replay_uses_isolated_pre_existing_state() {
    let home = home();
    home.install_note();
    let opener = note_workflow(
        "opener",
        json!({}),
        json!([{"id": "opened", "task": {"create": {
            "assignee": "owner", "title": "event.payload.text", "category": "factures",
            "data": {}, "waiting_for": {"reference": "event.payload.text"}
        }}}]),
    );
    home.activate(&opener);
    let opened = home.run_note("opener", "O-1", "existing");
    assert_eq!(opened.state.as_deref(), Some("succeeded"));
    assert_eq!(opened.task_ids.len(), 1);
    let live_task_id = opened.task_ids[0].clone();
    let live_task = home.engine.task(&live_task_id).unwrap().unwrap();
    assert_eq!(
        (live_task.item.state.as_str(), live_task.item.revision),
        ("waiting", 0)
    );

    let target = note_workflow(
        "target",
        json!({"recorded": {"type": "boolean"}}),
        json!([
            {"id": "record", "seen": {"set": "receipts", "key": "event.payload.text", "mode": "add"}},
            {"id": "out", "output": {"recorded": "record.added"}}
        ]),
    );
    home.activate(&target);
    let live = home.run_note("target", "T-1", "existing");
    assert_eq!(live.state.as_deref(), Some("succeeded"));
    let closing = note_workflow(
        "target",
        json!({"seen": {"type": "boolean"}}),
        json!([
            {"id": "found", "task": {"find": {
                "category": "'factures'", "waiting_for": {"reference": "event.payload.text"}
            }}},
            {"id": "close", "task": {
                "update": "found.task_id", "state": "'done'",
                "revision": "found.revision", "result": "'closed'"
            }},
            {"id": "known", "seen": {"set": "receipts", "key": "event.payload.text", "mode": "check"}},
            {"id": "out", "output": {"seen": "known.seen"}}
        ]),
    );
    let card = home.proposed(&closing);
    let before = home.live("target");

    let report = preview(home.replay(&card, 10));
    assert_eq!(report.events.len(), 1);
    let event = &report.events[0];
    assert_eq!(event.outcome, ReplayEventOutcome::Completed);
    assert_eq!(
        event
            .tasks
            .iter()
            .map(|task| (task.id.as_str(), task.action, task.state.as_str()))
            .collect::<Vec<_>>(),
        [(live_task_id.as_str(), ReplayTaskEffectKind::Updated, "done")]
    );
    assert_eq!(
        event.seen,
        [crate::engine::simulation::ReplaySeenEffect {
            set: "receipts".into(),
            mode: SeenMode::Check,
            result: true,
        }]
    );
    assert_eq!(
        event.outputs,
        [crate::engine::simulation::ReplayOutputEffect {
            name: "seen".into(),
            value: Some(json!(true)),
        }]
    );
    assert_eq!(home.live("target"), before);
    let after_task = home.engine.task(&live_task_id).unwrap().unwrap();
    assert_eq!(
        (after_task.item.state.as_str(), after_task.item.revision),
        ("waiting", 0)
    );
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM waiting_task_key"),
        1
    );
    assert_eq!(
        home.count("SELECT CAST(COUNT(*) AS TEXT) FROM seen_key WHERE workflow_id='target'"),
        1
    );
}

/// A host tool that records any attempt to call it; the preview must not reach it.
#[derive(Default)]
struct CountingTools(AtomicUsize);

impl Actuator for CountingTools {
    type Request = ToolRequest;
    type Response = ToolAnswer;
    type Error = ToolFailure;

    fn effect_class(&self, _: &ToolRequest) -> EffectClass {
        EffectClass::NonIdempotent
    }

    fn perform(
        &self,
        _: Permit,
        request: ToolRequest,
    ) -> ActuatorFuture<'_, ToolAnswer, ToolFailure> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            let _ = request;
            EffectOutcome::Failed(ToolFailure::Unavailable("not called in replay".into()))
        })
    }
}

impl PersonaTools for CountingTools {
    fn describe(&self, persona: &str, server: &str, name: &str) -> Option<ToolDescription> {
        (persona == "budget" && server == "s" && name == "t")
            .then_some(ToolDescription { input_schema: None })
    }
}

/// A host persona that records any attempt to run a turn; the preview must not reach it.
#[derive(Default)]
struct CountingAgents(AtomicUsize);

impl PersonaAgents for CountingAgents {
    fn serves(&self, persona: &str) -> bool {
        persona == "budget"
    }

    fn run(&self, _: AgentRequest) -> AgentFuture<'_> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Err(AgentFailure::Unavailable) })
    }
}

/// The ports a candidate needs to pass proposal validation, with counters the preview must leave
/// at zero.
struct Ports {
    tools: Arc<CountingTools>,
    agents: Arc<CountingAgents>,
    models: Arc<ScriptedModels>,
    transforms: Arc<ScriptedTransforms>,
}

fn ports(home: &Home) -> Ports {
    let tools = Arc::new(CountingTools::default());
    let agents = Arc::new(CountingAgents::default());
    let models = Arc::new(ScriptedModels::default());
    let transforms = Arc::new(ScriptedTransforms::default());
    home.engine.set_tools(tools.clone());
    home.engine.set_agents(agents.clone());
    home.engine.set_models(models.clone());
    home.engine.set_transform_runner(transforms.clone());
    Ports {
        tools,
        agents,
        models,
        transforms,
    }
}

// Given candidates with a tool, decision model, persona turn, transform and ask step, each after
//   a deterministic task creation, and host ports that would record or perform them
// When each pending modification is previewed over a retained note event
// Then each stops before the external or interactive step with its explicit partial/would-ask
//   outcome, keeps the task created before the stop, never calls a host port, never leaks the
//   note's text in the summary, and leaves live cards, runs and tasks unchanged
fn create_step() -> Value {
    json!({"id": "make", "task": {"create": {
        "assignee": "owner", "title": "event.payload.text", "category": "notes", "data": {}
    }}})
}

#[test]
fn simulation_replay_marks_partial_and_would_ask_without_calling_ports() {
    let secret = "secret-token-99";
    type Check = fn(&ReplayReport, &str);
    type Case = (&'static str, fn() -> (Value, Value, Check));
    let cases: Vec<Case> = vec![
        ("tool", || {
            (
                json!({"ok": {"type": "boolean"}}),
                json!([
                    create_step(),
                    {"id": "call", "tool": {
                        "server": "s", "name": "t", "arguments": {},
                        "result": {"ok": {"type": "boolean"}}
                    }},
                    {"id": "out", "output": {"ok": "call.ok"}}
                ]),
                |report, secret| {
                    assert_eq!(
                        report.events[0].outcome,
                        ReplayEventOutcome::Partial {
                            step_id: "call".into(),
                            reason: ReplayPartialReason::Tool,
                        }
                    );
                    assert_eq!(
                        report.events[0].tasks[0].action,
                        ReplayTaskEffectKind::Created
                    );
                    assert!(report.partial);
                    assert!(!format!("{report:?}").contains(secret));
                },
            )
        }),
        ("model", || {
            (
                json!({"ok": {"type": "boolean"}}),
                json!([
                    create_step(),
                    {"id": "triage", "decide": {
                        "question": "Which?",
                        "answers": {
                            "first": [{"id": "first_out", "output": {"ok": "True"}}],
                            "second": [{"id": "second_out", "output": {"ok": "False"}}],
                            "unsure": [{"id": "unsure_out", "output": {"ok": "False"}}]
                        }
                    }},
                ]),
                |report, _| {
                    assert_eq!(
                        report.events[0].outcome,
                        ReplayEventOutcome::Partial {
                            step_id: "triage".into(),
                            reason: ReplayPartialReason::Model,
                        }
                    );
                    assert_eq!(
                        report.events[0].tasks[0].action,
                        ReplayTaskEffectKind::Created
                    );
                    assert!(report.partial);
                },
            )
        }),
        ("persona", || {
            (
                json!({"label": {"type": "string"}}),
                json!([
                    create_step(),
                    {"id": "classify", "agent": {
                        "goal": "Say something.",
                        "arguments": {"text": "event.payload.text"},
                        "tools": [], "max_turns": 1, "max_output_tokens": 16, "timeout_s": 5
                    }},
                    {"id": "out", "output": {"label": "classify.answer"}}
                ]),
                |report, _| {
                    assert_eq!(
                        report.events[0].outcome,
                        ReplayEventOutcome::Partial {
                            step_id: "classify".into(),
                            reason: ReplayPartialReason::Persona,
                        }
                    );
                    assert_eq!(
                        report.events[0].tasks[0].action,
                        ReplayTaskEffectKind::Created
                    );
                    assert!(report.partial);
                },
            )
        }),
        ("transform", || {
            (
                json!({"n": {"type": "integer"}}),
                json!([
                    create_step(),
                    {"id": "shape", "transform": {
                        "program": "1", "arguments": {},
                        "result": {"n": {"type": "integer"}}
                    }},
                    {"id": "out", "output": {"n": "shape.n"}}
                ]),
                |report, _| {
                    assert_eq!(
                        report.events[0].outcome,
                        ReplayEventOutcome::Partial {
                            step_id: "shape".into(),
                            reason: ReplayPartialReason::Transform,
                        }
                    );
                    assert!(report.partial);
                },
            )
        }),
        ("ask", || {
            (
                json!({"ok": {"type": "boolean"}}),
                json!([
                    create_step(),
                    {"id": "confirm", "ask": {
                        "context": "event.payload.text",
                        "options": ["yes", "no"],
                        "on_answer": {
                            "yes": [{"id": "yes_out", "output": {"ok": "True"}}],
                            "no": [{"id": "no_out", "output": {"ok": "False"}}]
                        },
                        "on_refused": [{"id": "refused_out", "output": {"ok": "False"}}]
                    }}
                ]),
                |report, secret| {
                    assert_eq!(
                        report.events[0].outcome,
                        ReplayEventOutcome::WouldAsk {
                            step_id: "confirm".into(),
                            options: vec!["yes".into(), "no".into()],
                        }
                    );
                    assert_eq!(
                        report.events[0].tasks[0].action,
                        ReplayTaskEffectKind::Created
                    );
                    assert!(report.partial);
                    assert!(!format!("{report:?}").contains(secret));
                },
            )
        }),
    ];
    for (label, build) in cases {
        let home = home();
        home.install_note();
        home.activate(&note_echo("matin"));
        let live = home.run_note("matin", "R-1", secret);
        assert_eq!(live.state.as_deref(), Some("succeeded"));
        let live_ports = ports(&home);
        let (outputs, steps, check) = build();
        let candidate = note_workflow("matin", outputs, steps);
        let card = home.proposed(&candidate);
        let before = home.live("matin");
        let report = preview(home.replay(&card, 10));
        assert_eq!(report.events.len(), 1, "{label}");
        check(&report, secret);
        assert_eq!(home.live("matin"), before, "{label}");
        assert_eq!(live_ports.tools.0.load(Ordering::SeqCst), 0, "{label}");
        assert_eq!(live_ports.agents.0.load(Ordering::SeqCst), 0, "{label}");
        assert_eq!(live_ports.models.counts(), (0, 0), "{label}");
        assert_eq!(live_ports.transforms.calls(), 0, "{label}");
    }
}

// Given a preview of a pending modification, then a new event on the still-active version
// When the owner runs the live workflow after the preview
// Then the real execution still runs the active version and changes only the live state
#[test]
fn simulation_preview_leaves_real_execution_unchanged() {
    let home = home();
    home.install_note();
    home.activate(&note_echo("matin"));
    home.run_note("matin", "R-1", "first");
    let ticket = note_workflow(
        "matin",
        json!({}),
        json!([{"id": "made", "task": {"create": {
            "assignee": "owner", "title": "event.payload.text", "category": "notes", "data": {}
        }}}]),
    );
    let card = home.proposed(&ticket);
    let report = preview(home.replay(&card, 10));
    assert_eq!(report.events.len(), 1);
    assert_eq!(report.events[0].outcome, ReplayEventOutcome::Completed);
    assert_eq!(report.events[0].tasks.len(), 1);
    assert!(home.tasks().is_empty());
    let active_hash = home
        .engine
        .workflow("matin")
        .unwrap()
        .unwrap()
        .definition_hash;

    let live = home.run_note("matin", "R-2", "second");
    assert_eq!(live.state.as_deref(), Some("succeeded"));
    assert!(home.tasks().is_empty());
    assert_eq!(
        home.engine
            .workflow("matin")
            .unwrap()
            .unwrap()
            .definition_hash,
        active_hash
    );
    assert_eq!(
        home.engine.card(&card.id).unwrap().unwrap().state,
        "pending"
    );
}

// Given a pending modification, one home with no retained input and one whose selected event lost
//   its payload or was changed
// When each is previewed
// Then no history is reported distinctly, a missing or changed input is reported with its
//   admission id and reason, and nothing is executed or changed
#[test]
fn simulation_replay_distinguishes_no_history_and_missing_data() {
    let empty = home();
    empty.install_note();
    empty.activate(&note_echo("matin"));
    let card = empty.proposed(&note_close_workflow("matin"));
    let active = empty.engine.workflow("matin").unwrap().unwrap();
    let proposed_hash = card.change.as_ref().unwrap().proposed_hash.clone();
    assert_eq!(
        empty.replay(&card, 10),
        ReplayOutcome::NoHistory {
            card_id: card.id.clone(),
            binding: card.binding.clone(),
            workflow_id: "matin".into(),
            base_version: 1,
            base_hash: active.definition_hash.unwrap(),
            proposed_version: 2,
            proposed_hash,
            snapshot_ms: morning().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64,
        }
    );

    for (mutation, reason) in [
        (
            "UPDATE event SET payload=NULL WHERE admission_id=",
            ReplayOutcomeInputUnavailable::MissingPayload,
        ),
        (
            "UPDATE event SET payload='{\"tampered\":true}' WHERE admission_id=",
            ReplayOutcomeInputUnavailable::ChangedContent,
        ),
    ] {
        let home = home();
        home.install_note();
        home.activate(&note_echo("matin"));
        let live = home.run_note("matin", "R-1", "first");
        let card = home.proposed(&note_close_workflow("matin"));
        home.execute(format!("{mutation}{}{}", live.admission_id, ";"));
        let before = home.live("matin");
        assert_eq!(
            home.replay(&card, 10),
            ReplayOutcome::InputUnavailable {
                admission_id: live.admission_id,
                reason,
            }
        );
        assert_eq!(home.live("matin"), before);
    }
}

// Given a workflow triggered by the clock at 11:00, its retained clock event, and a pending
//   modification proposed after the snapshot clock moved to 13:00
// When the modification is previewed
// Then the replay clock is the event's 11:00 time (not the snapshot time) and the live run and
//   card are unchanged
#[test]
fn simulation_replay_preserves_event_time_for_clock_triggers() {
    let home = home();
    let clock_workflow = |id: &str, at: &str| {
        workflow_with(
            id,
            json!([{"event": "clock.once@1", "at": at}]),
            json!({"hour": {"type": "integer"}}),
            json!([{"id": "emit", "output": {"hour": "dates.hour(now)"}}]),
        )
    };
    home.activate(&clock_workflow("batch", "2026-12-09T11:00:00+01:00"));
    home.clock.advance(HOUR);
    assert_eq!(home.rt.block_on(home.engine.wake_due_clocks()).unwrap(), 1);
    let live = home.runs("batch");
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].state, "succeeded");
    assert_eq!(live[0].event_kind.as_deref(), Some("clock.once@1"));
    home.clock.advance(2 * HOUR);
    let card = home.proposed(&clock_workflow("batch", "2026-12-09T14:00:00+01:00"));
    let before = home.live("batch");
    let report = preview(home.replay(&card, 10));
    assert_eq!(report.events.len(), 1);
    let event = &report.events[0];
    assert_eq!(
        (event.kind.as_str(), event.occurred.as_str()),
        ("clock.once", "2026-12-09T11:00:00+01:00")
    );
    assert_eq!(event.outcome, ReplayEventOutcome::Completed);
    assert_eq!(
        event.outputs,
        [crate::engine::simulation::ReplayOutputEffect {
            name: "hour".into(),
            value: Some(json!(11)),
        }]
    );
    assert_eq!(
        report.snapshot_ms,
        morning().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64
            + 3 * HOUR.as_millis() as i64
    );
    assert_eq!(home.live("batch"), before);
}

// Given a pending workflow whose only step finds a waiting task that does not exist
// When the modification is previewed over a retained note event
// Then the run is reported failed under its closed stable code at that step (not partial), and
//   no task or other live state changed
#[test]
fn simulation_replay_records_a_deterministic_failure_by_its_closed_code() {
    let home = home();
    home.install_note();
    home.activate(&note_echo("matin"));
    assert_eq!(
        home.run_note("matin", "R-1", "absent").state.as_deref(),
        Some("succeeded")
    );
    let failing = note_workflow(
        "matin",
        json!({}),
        json!([{"id": "found", "task": {"find": {
            "category": "'factures'", "waiting_for": {"reference": "event.payload.text"}
        }}}]),
    );
    let card = home.proposed(&failing);
    let before = home.live("matin");
    let report = preview(home.replay(&card, 10));
    assert_eq!(report.events.len(), 1);
    let event = &report.events[0];
    assert_eq!(
        event.outcome,
        ReplayEventOutcome::Failed {
            step_id: Some("found".into()),
            code: Some("task_not_found".into()),
        }
    );
    assert!(!report.partial);
    assert!(event.tasks.is_empty() && event.outputs.is_empty());
    assert_eq!(home.live("matin"), before);
}

// Given a pending workflow whose first step writes an output literally named `error` from the
//   event text, and whose next task step fails to build its task
// When the modification is previewed over the retained note
// Then the failure is attributed to the failing task step with no guessed code, never to the
//   earlier output's `error` value
#[test]
fn simulation_replay_attributes_failure_to_the_failing_step_not_an_output_error_field() {
    let home = home();
    home.install_note();
    home.activate(&note_echo("errors"));
    home.run_note("errors", "ref", "customer_private");
    let failing = note_workflow(
        "errors",
        json!({"error": {"type": "string"}}),
        json!([
            {"id": "stored", "output": {"error": "event.payload.text"}},
            {"id": "broken", "task": {"create": {
                "assignee": "owner", "title": "''", "category": "memo", "data": {}
            }}}
        ]),
    );
    let card = home.proposed(&failing);
    let report = preview(home.replay(&card, 1));
    assert_eq!(report.events.len(), 1);
    assert_eq!(
        report.events[0].outcome,
        ReplayEventOutcome::Failed {
            step_id: Some("broken".into()),
            code: None,
        }
    );
}

// Given a pending workflow with a transform step and a host transform runner that records any
//   availability probe
// When the modification is previewed
// Then validation makes no port call at all and the run stops as a partial transform step
#[test]
fn simulation_replay_validation_calls_no_host_port_metadata() {
    use crate::ports::transform::{TransformReply, TransformRequest, TransformRunner};

    struct Recorder(AtomicUsize);

    impl TransformRunner for Recorder {
        fn available(&self) -> Result<(), String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn run(&self, _: TransformRequest) -> TransformReply {
            panic!("a preview must never execute a transform")
        }
    }

    let home = home();
    home.install_note();
    home.activate(&note_echo("offline"));
    home.run_note("offline", "r", "x");
    let recorder = Arc::new(Recorder(AtomicUsize::new(0)));
    home.engine.set_transform_runner(recorder.clone());
    let candidate = note_workflow(
        "offline",
        json!({}),
        json!([{"id": "shape", "transform": {
            "program": "1", "arguments": {},
            "result": {"n": {"type": "integer"}}
        }}]),
    );
    let card = home.proposed(&candidate);
    recorder.0.store(0, Ordering::SeqCst);
    let report = preview(home.replay(&card, 1));
    assert!(report.partial);
    assert_eq!(
        report.events[0].outcome,
        ReplayEventOutcome::Partial {
            step_id: "shape".into(),
            reason: ReplayPartialReason::Transform,
        }
    );
    assert_eq!(recorder.0.load(Ordering::SeqCst), 0);
}

/// A webhook workflow whose only output is the Paris hour of the event time.
fn webhook_clock_workflow() -> Value {
    workflow_with(
        "archive",
        json!([{"event": "webhook.wake@1", "source": "webhook", "generation": 1}]),
        json!({"hour": {"type": "integer"}}),
        json!([{"id": "when", "output": {"hour": "dates.hour(now)"}}]),
    )
}

// Given a webhook workflow whose two retained events include an accepted pre-epoch timestamp
// When the latest event alone is previewed, then both events are requested
// Then the latest previews at its own historical time, and including the pre-epoch event is
//   refused as InputUnavailable InvalidEventTime for that admission before any run, with live
//   execution and state unchanged
#[test]
fn simulation_replay_rejects_pre_epoch_trigger_time_as_input_unavailable() {
    let home = home();
    let verifier = "a".repeat(64);
    assert!(matches!(
        home.rt
            .block_on(home.engine.provision_webhook("archive", &verifier, false))
            .unwrap(),
        WebhookProvisioned::Provisioned { generation: 1 }
    ));
    home.activate(&webhook_clock_workflow());
    let mut early = None;
    for (id, occurred) in [("a", "1969-12-31T12:15:00Z"), ("b", "2026-12-05T05:23:00Z")] {
        let event = bytes(&json!({
            "id": id,
            "kind": "webhook.wake@1",
            "occurred": occurred,
            "payload": {}
        }));
        match home
            .rt
            .block_on(home.engine.admit_webhook(&verifier, &event))
            .unwrap()
        {
            WebhookEvent::Admitted { admission_id } => {
                if id == "a" {
                    early = Some(admission_id);
                }
            }
            other => panic!("not admitted: {other:?}"),
        }
    }
    assert_eq!(home.rt.block_on(home.engine.drive_webhook()).unwrap(), 2);
    assert_eq!(
        home.text(
            "SELECT group_concat(state) FROM (SELECT state FROM run ORDER BY admission_sequence)"
                .into()
        )
        .as_deref(),
        Some("failed,succeeded")
    );
    let mut candidate = webhook_clock_workflow();
    candidate["steps"][0]["id"] = json!("when_new");
    let card = home.proposed(&candidate);
    let before = home.live("archive");
    let recent = preview(home.replay(&card, 1));
    assert_eq!(recent.events.len(), 1);
    assert_eq!(recent.events[0].outputs[0].value, Some(json!(6)));
    assert!(recent.history_truncated && !recent.truncated);
    assert_eq!(
        home.replay(&card, 2),
        ReplayOutcome::InputUnavailable {
            admission_id: early.unwrap(),
            reason: ReplayOutcomeInputUnavailable::InvalidEventTime,
        }
    );
    // Refusing the older input leaves the recent preview reproducibly intact.
    assert_eq!(preview(home.replay(&card, 1)), recent);
    assert_eq!(home.live("archive"), before);
}

// Given a pending owner-done workflow rebound to task B while the retained completion belongs
//   to task A, and then B is completed
// When the modification is previewed before and after B's completion
// Then A's completion is never previewed as B's (NoHistory), then the now-stale B binding is
//   invalidated, while live execution keeps waking only the active task's completion
#[test]
fn simulation_replay_owner_done_matches_exact_task_revision_binding() {
    let home = home();
    let a = home.owner_task("invoice A");
    let b = home.owner_task("invoice B");
    let definition = |task_id: &str| {
        workflow_with(
            "finish",
            json!([{"event": "kanban.owner_done@1", "task_id": task_id, "revision": 0}]),
            json!({"done": {"type": "boolean"}}),
            json!([{"id": "record", "output": {"done": "True"}}]),
        )
    };
    home.activate(&definition(&a));
    home.rt
        .block_on(home.engine.finish_task_as_owner(&a, 0))
        .unwrap();
    assert_eq!(home.rt.block_on(home.engine.drive_owner_done()).unwrap(), 1);
    let card = home.proposed(&definition(&b));
    let before = home.replay(&card, 10);
    assert!(
        matches!(before, ReplayOutcome::NoHistory { .. }),
        "{before:?}"
    );
    home.rt
        .block_on(home.engine.finish_task_as_owner(&b, 0))
        .unwrap();
    assert_eq!(home.rt.block_on(home.engine.drive_owner_done()).unwrap(), 0);
    assert_eq!(home.replay(&card, 10), ReplayOutcome::Invalidated);
}

// Given a preview with exactly 32 effects (31 seen checks plus one output), a loop producing
//   exactly 32 effects followed by a non-writing step, and a loop producing 34 effects
// When each modification is previewed
// Then only the omitted real effect marks truncation; the exact 32-effect events and the
//   non-writing step stay untruncated
#[test]
fn simulation_replay_effect_bound_marks_only_omitted_effects() {
    let summary = home();
    summary.install_note();
    summary.activate(&note_echo("summary"));
    summary.run_note("summary", "old", "alpha");
    let mut steps = Vec::new();
    for i in 0..31 {
        steps.push(json!({
            "id": format!("check{i}"),
            "seen": {"set": "notes", "key": "event.payload.text", "mode": "check"}
        }));
    }
    steps.push(json!({"id": "stored", "output": {"ok": "True"}}));
    let card = summary.proposed(&note_workflow(
        "summary",
        json!({"ok": {"type": "boolean"}}),
        json!(steps),
    ));
    let report = preview(summary.replay(&card, 1));
    let event = &report.events[0];
    assert_eq!(event.outcome, ReplayEventOutcome::Completed);
    assert_eq!((event.seen.len(), event.outputs.len()), (31, 1));
    assert!(!event.truncated && !report.truncated);

    let loop_home = home();
    loop_home.install_note();
    loop_home.activate(&note_echo("loopcap"));
    let items16 = (0..16).map(|i| format!("line{i}")).collect();
    loop_home.run_note_items("loopcap", "r16", "order", Some(items16));
    let candidate = note_workflow(
        "loopcap",
        json!({}),
        json!([
            {"id": "guard", "if": "is_set(event.payload.items)", "then": [
                {"id": "each", "loop": {
                    "over": "event.payload.items", "max": 20, "as": "item", "do": [
                        {"id": "made", "task": {"create": {
                            "assignee": "owner", "title": "item", "category": "memo", "data": {}
                        }}},
                        {"id": "marked", "seen": {"set": "notes", "key": "item", "mode": "add"}}
                    ]
                }}
            ], "else": []},
            {"id": "audit", "if": "False", "then": [create_step()], "else": []}
        ]),
    );
    let card = loop_home.proposed(&candidate);
    let report = preview(loop_home.replay(&card, 1));
    let event = &report.events[0];
    assert_eq!(event.outcome, ReplayEventOutcome::Completed);
    assert_eq!(
        (event.tasks.len(), event.seen.len(), event.outputs.len()),
        (16, 16, 0)
    );
    assert!(!event.truncated && !report.truncated);

    let items17 = (0..17).map(|i| format!("line{i}")).collect();
    loop_home.run_note_items("loopcap", "r17", "order", Some(items17));
    let report = preview(loop_home.replay(&card, 1));
    let event = &report.events[0];
    assert_eq!(event.outcome, ReplayEventOutcome::Completed);
    assert_eq!(
        event.tasks.len() + event.seen.len() + event.outputs.len(),
        32
    );
    assert!(event.truncated && report.truncated);
}

// Given a home with a live task and a modification whose deterministic steps never read tasks,
//   and a modification with no retained history at all
// When each snapshot is taken
// Then unused current state is not loaded, and empty history loads no task or seen state
#[test]
fn simulation_snapshot_skips_unused_current_state() {
    let output_home = home();
    output_home.install_note();
    output_home.owner_task("unrelated");
    output_home.activate(&note_echo("inbox"));
    output_home.run_note("inbox", "ref", "alpha");
    let output_only = output_home.proposed(&note_workflow(
        "inbox",
        json!({"text": {"type": "string"}}),
        json!([{"id": "emit", "output": {"text": "event.payload.text"}}]),
    ));
    let snapshot = ready(output_home.snapshot(&output_only, 10));
    assert!(snapshot.tasks.is_empty());
    assert!(snapshot.waiting_keys.is_empty());
    assert!(snapshot.seen_keys.is_empty());

    let empty = home();
    empty.install_note();
    empty.owner_task("unrelated");
    empty.activate(&note_echo("inbox"));
    let card = empty.proposed(&note_close_workflow("inbox"));
    let snapshot = ready(empty.snapshot(&card, 10));
    assert!(snapshot.inputs.is_empty());
    assert!(snapshot.tasks.is_empty());
    assert!(snapshot.waiting_keys.is_empty());
    assert!(snapshot.seen_keys.is_empty());
    assert!(snapshot.kind_definitions.is_empty());
}

// Given a loop workflow with 15, 16 and 17 retained items and an output step after the loop
// When the modification is previewed over all three events
// Then each event's own effect list is bounded independently: 31 effects stay whole while 32
//   listed effects with an output left over truncate only the truncated event, and every event
//   still completes
#[test]
fn simulation_replay_truncates_each_event_independently() {
    let home = home();
    home.install_note();
    home.activate(&note_echo("loopcap"));
    for n in [15, 16, 17] {
        let items = (0..n).map(|i| format!("line{i}")).collect();
        home.run_note_items("loopcap", &format!("r{n}"), "order", Some(items));
    }
    let card = home.proposed(&note_workflow(
        "loopcap",
        json!({"ok": {"type": "boolean"}}),
        json!([
            {"id": "guard", "if": "is_set(event.payload.items)", "then": [
                {"id": "each", "loop": {
                    "over": "event.payload.items", "as": "item", "max": 20, "do": [
                        {"id": "made", "task": {"create": {
                            "assignee": "owner", "title": "item", "category": "memo", "data": {}
                        }}},
                        {"id": "marked", "seen": {"set": "notes", "key": "item", "mode": "add"}}
                    ]
                }}
            ], "else": []},
            {"id": "out", "output": {"ok": "True"}}
        ]),
    ));
    let report = preview(home.replay(&card, 3));
    assert!(report.truncated);
    assert_eq!(report.events.len(), 3);
    for (event, (effects, truncated)) in
        report
            .events
            .iter()
            .zip([(31, false), (32, true), (32, true)])
    {
        assert_eq!(event.outcome, ReplayEventOutcome::Completed);
        assert_eq!(
            (
                event.outputs.len() + event.seen.len() + event.tasks.len(),
                event.truncated
            ),
            (effects, truncated)
        );
    }
}

// Given a home with 19,999 live tasks and one event kind schema, then one more task, and
//   modifications whose steps both do and do not read tasks
// When each snapshot is taken, then replayed
// Then exactly 20,000 relevant rows load and the next row is refused as StateTooLarge; unused
//   task, waiting and seen state is never loaded; the task-free previews still run or report no
//   history with the live state unchanged
#[test]
fn simulation_snapshot_state_row_bound_is_exact_and_unused_tasks_are_skipped() {
    let home = home();
    home.install_note();
    for id in ["empty", "echo", "read"] {
        home.activate(&note_echo(id));
    }
    for id in ["echo", "read"] {
        home.run_note(id, "ref", "invoice");
    }
    let empty = home.proposed(&note_close_workflow("empty"));
    let read = home.proposed(&note_close_workflow("read"));
    let echo = home.proposed(&note_workflow(
        "echo",
        json!({"value": {"type": "string"}}),
        json!([{"id": "label", "output": {"value": "event.payload.text"}}]),
    ));
    let max = crate::store::simulation::MAX_REPLAY_STATE_ROWS;
    home.execute(format!(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<{})
         INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,
                          required_rights,evidence)
         SELECT 'memo:'||i,'Other','Description','task','memo','todo','owner','owner','[]','[]' FROM n;",
        max - 1
    ));
    let exact = ready(home.snapshot(&read, 1));
    assert_eq!(
        (exact.tasks.len(), exact.kind_definitions.len()),
        (max - 1, 1)
    );
    drop(exact);
    home.owner_task("over the limit");
    assert_eq!(home.replay(&read, 1), ReplayOutcome::StateTooLarge);
    for card in [&empty, &echo] {
        let snapshot = ready(home.snapshot(card, 1));
        assert!(
            snapshot.tasks.is_empty()
                && snapshot.waiting_keys.is_empty()
                && snapshot.seen_keys.is_empty()
        );
    }
    assert!(matches!(
        home.replay(&empty, 1),
        ReplayOutcome::NoHistory { .. }
    ));
    assert_eq!(
        preview(home.replay(&echo, 1)).events[0].outputs[0].value,
        Some(json!("invoice"))
    );
}

// Given candidates with a tool, decision model, persona turn and transform step, and host ports
//   whose availability can be switched off
// When each candidate is proposed while its port is unavailable, then with it available, then
//   previewed while it is unavailable again, then approved while it stays unavailable
// Then proposal refuses the unavailable port with its diagnostic, the preview stops as a partial
//   step without probing any port, and approval refuses the candidate while probing it again
#[test]
fn simulation_replay_skips_port_capability_checks_only_while_previewing() {
    use crate::ports::models::{CompleteRequest, DecideRequest, Decision, ModelFuture, Models};
    use crate::ports::transform::{TransformReply, TransformRequest, TransformRunner};
    use std::sync::atomic::AtomicBool;

    #[derive(Default)]
    struct Gate {
        calls: AtomicUsize,
        enabled: AtomicBool,
    }

    impl Gate {
        fn available_now(&self) -> bool {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.enabled.load(Ordering::SeqCst)
        }
    }

    impl TransformRunner for Gate {
        fn available(&self) -> Result<(), String> {
            self.available_now()
                .then_some(())
                .ok_or_else(|| "offline".into())
        }

        fn run(&self, _: TransformRequest) -> TransformReply {
            panic!("a preview must never execute a transform")
        }
    }

    impl Models for Gate {
        fn supports(&self, _: &str) -> bool {
            self.available_now()
        }

        fn decide(&self, _: DecideRequest) -> ModelFuture<'_, Decision> {
            panic!("a preview must never run a decision model")
        }

        fn complete(&self, _: CompleteRequest) -> ModelFuture<'_, Value> {
            panic!("a preview must never run a model")
        }
    }

    impl PersonaAgents for Gate {
        fn serves(&self, _: &str) -> bool {
            self.available_now()
        }

        fn run(&self, _: AgentRequest) -> AgentFuture<'_> {
            panic!("a preview must never run a persona turn")
        }
    }

    impl Actuator for Gate {
        type Request = ToolRequest;
        type Response = ToolAnswer;
        type Error = ToolFailure;

        fn effect_class(&self, _: &ToolRequest) -> EffectClass {
            panic!("a preview must never classify a tool call")
        }

        fn perform(
            &self,
            _: Permit,
            _: ToolRequest,
        ) -> ActuatorFuture<'_, ToolAnswer, ToolFailure> {
            panic!("a preview must never call a tool")
        }
    }

    impl PersonaTools for Gate {
        fn describe(&self, _: &str, _: &str, _: &str) -> Option<ToolDescription> {
            self.available_now()
                .then_some(ToolDescription { input_schema: None })
        }
    }

    for (step, reason, code) in [
        (
            json!({"id": "remote", "tool": {
                "server": "s", "name": "t", "arguments": {},
                "result": {"ok": {"type": "boolean"}}
            }}),
            ReplayPartialReason::Tool,
            "unavailable_tool",
        ),
        (
            json!({"id": "remote", "agent": {
                "goal": "Classify", "arguments": {}, "tools": [],
                "max_turns": 1, "max_output_tokens": 16, "timeout_s": 5
            }}),
            ReplayPartialReason::Persona,
            "unavailable_persona",
        ),
        (
            json!({"id": "remote", "transform": {
                "program": "1", "arguments": {}, "result": {"n": {"type": "integer"}}
            }}),
            ReplayPartialReason::Transform,
            "transform_unavailable",
        ),
        (
            json!({"id": "remote", "decide": {
                "question": "Publish?",
                "answers": {"allow": [], "deny": [], "unsure": []}
            }}),
            ReplayPartialReason::Model,
            "unavailable_model",
        ),
    ] {
        let home = home();
        home.install_note();
        home.activate(&note_echo("gate"));
        home.run_note("gate", "r", "x");
        let gate = Arc::new(Gate::default());
        home.engine.set_transform_runner(gate.clone());
        home.engine.set_models(gate.clone());
        home.engine.set_tools(gate.clone());
        home.engine.set_agents(gate.clone());
        let candidate = note_workflow("gate", json!({}), json!([step]));
        let Proposal::Invalid(errors) = home.propose(&candidate) else {
            panic!("unavailable {reason:?} proposed");
        };
        assert!(
            errors.iter().any(|error| error.code == code),
            "{reason:?} {errors:?}"
        );
        gate.enabled.store(true, Ordering::SeqCst);
        let card = home.proposed(&candidate);
        gate.enabled.store(false, Ordering::SeqCst);
        assert!(gate.calls.swap(0, Ordering::SeqCst) > 0);
        let report = preview(home.replay(&card, 1));
        assert_eq!(
            report.events[0].outcome,
            ReplayEventOutcome::Partial {
                step_id: "remote".into(),
                reason
            }
        );
        assert_eq!(gate.calls.load(Ordering::SeqCst), 0, "{reason:?}");
        assert!(
            matches!(home.answer(&card, "approve"), CardAnswered::Invalidated(_)),
            "{reason:?}"
        );
        assert!(gate.calls.load(Ordering::SeqCst) > 0, "{reason:?}");
        assert_eq!(
            home.engine
                .workflow("gate")
                .unwrap()
                .unwrap()
                .item
                .active_version,
            Some(1)
        );
    }
}

// Given a home whose relevant task state exceeds the snapshot bound
// When a modification that reads tasks is previewed
// Then the preview is refused explicitly instead of dropping tasks, and live state is unchanged
#[test]
fn simulation_snapshot_refuses_oversized_current_state_explicitly() {
    let home = home();
    home.install_note();
    home.activate(&note_echo("big"));
    home.run_note("big", "r", "alpha");
    let count = crate::store::simulation::MAX_REPLAY_STATE_ROWS + 1;
    home.execute(format!(
        "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x <= {count})
         INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,
                          required_rights,evidence)
         SELECT 'bulk-'||x,'t','d','task','c','todo','owner','owner','[]','[]' FROM n;"
    ));
    let card = home.proposed(&note_close_workflow("big"));
    let before = home.live("big");
    assert_eq!(home.replay(&card, 10), ReplayOutcome::StateTooLarge);
    assert_eq!(home.live("big"), before);
}

// Test cases: bounded synthetic events through the private simulation with canned ports.

use crate::engine::test_cases::TestCasesOutcome;
use assistant_api::web::{TestCase, TestCasesReport, TestVerdict};

fn note_event(text: &str) -> Value {
    json!({"event": {"payload": {"reference": "R-1", "text": text}}})
}

/// A case on a note event, with `fixtures` by step id and `expect` as the request body gives it.
fn test_case(name: &str, fixtures: Value, expect: Value) -> TestCase {
    let mut case = note_event("bonjour");
    case["name"] = json!(name);
    case["fixtures"] = fixtures;
    case["expect"] = expect;
    serde_json::from_value(case).unwrap()
}

fn ran(outcome: TestCasesOutcome) -> TestCasesReport {
    match outcome {
        TestCasesOutcome::Ran(report) => *report,
        other => panic!("not run: {other:?}"),
    }
}

impl Home {
    fn test_cases(&self, card: &CardItem, cases: &[TestCase]) -> TestCasesReport {
        ran(self
            .rt
            .block_on(self.engine.test_proposal(&card.id, cases))
            .unwrap())
    }

    /// Rows a test run must leave as they were in the live store.
    fn live_counts(&self) -> Vec<i64> {
        [
            "SELECT CAST(COUNT(*) AS TEXT) FROM run",
            "SELECT CAST(COUNT(*) AS TEXT) FROM task",
            "SELECT CAST(COUNT(*) AS TEXT) FROM event",
            "SELECT CAST(COUNT(*) AS TEXT) FROM effect",
            "SELECT CAST(COUNT(*) AS TEXT) FROM output",
            "SELECT CAST(COUNT(*) AS TEXT) FROM card",
            "SELECT CAST(COUNT(*) AS TEXT) FROM grant_right",
        ]
        .into_iter()
        .map(|sql| self.count(sql))
        .collect()
    }
}

fn triage_workflow(id: &str) -> Value {
    note_workflow(
        id,
        json!({"urgent": {"type": "boolean"}}),
        json!([{"id": "triage", "decide": {
            "question": "Urgent ?",
            "answers": {
                "first": [{"id": "first_out", "output": {"urgent": "True"}}],
                "second": [{"id": "second_out", "output": {"urgent": "False"}}],
                "unsure": [{"id": "unsure_out", "output": {"urgent": "False"}}]
            }
        }}]),
    )
}

// Given a proposed workflow with a decision, and a model port that would count any call
// When one case per branch runs with canned decisions
// Then each branch passes with its output, the steps path names the branch taken, the model port
//   is never reached, and the live store is unchanged
#[test]
fn test_cases_pass_on_every_decision_branch_without_touching_the_live_store() {
    let home = home();
    home.install_note();
    let ports = ports(&home);
    let card = home.proposed(&triage_workflow("triage"));
    let before = home.live_counts();
    let report = home.test_cases(
        &card,
        &[
            test_case(
                "première",
                json!({"triage": "first"}),
                json!({"outputs": {"urgent": true}}),
            ),
            test_case(
                "seconde",
                json!({"triage": "second"}),
                json!({"outputs": {"urgent": false}}),
            ),
            test_case(
                "incertain",
                json!({"triage": "unsure"}),
                json!({"outputs": {"urgent": false}}),
            ),
        ],
    );
    assert_eq!((report.passed, report.failed, report.partial), (3, 0, 0));
    assert_eq!(report.cases[0].steps, ["triage", "first_out"]);
    assert_eq!(report.cases[1].steps, ["triage", "second_out"]);
    assert_eq!(report.cases[0].state.as_deref(), Some("succeeded"));
    assert_eq!(ports.models.counts(), (0, 0));
    assert_eq!(home.live_counts(), before);
    // The card carries the report while its proposal stands.
    let shown = home.engine.card(&card.id).unwrap().unwrap();
    assert_eq!(shown.change.unwrap().test_report.unwrap().passed, 3);
}

// Given a workflow whose agent declares a result and a tool step with a declared result
// When the cases give canned answers
// Then the declared result and the canned tool content feed the next steps, and neither host
//   port is called nor any tool effect left behind
#[test]
fn test_cases_use_agent_and_tool_fixtures_downstream_and_dispatch_nothing() {
    let home = home();
    home.install_note();
    let ports = ports(&home);
    let card = home.proposed(&note_workflow(
        "chain",
        json!({"label": {"type": "string"}, "ok": {"type": "boolean"}}),
        json!([
            {"id": "classify", "agent": {
                "goal": "Classe la note.", "arguments": {"text": "event.payload.text"},
                "tools": [], "max_turns": 1, "max_output_tokens": 16, "timeout_s": 5,
                "result": {
                    "type": "object", "properties": {"label": {"type": "string"}},
                    "required": ["label"]
                }
            }},
            {"id": "call", "tool": {
                "server": "s", "name": "t", "arguments": {},
                "result": {"ok": {"type": "boolean"}}
            }},
            {"id": "out", "output": {"label": "classify.result.label", "ok": "call.ok"}}
        ]),
    ));
    let before = home.live_counts();
    let report = home.test_cases(
        &card,
        &[test_case(
            "chaîne",
            json!({"classify": {"label": "urgent"}, "call": {"ok": true}}),
            json!({"outputs": {"label": "urgent", "ok": true}}),
        )],
    );
    assert_eq!(report.cases[0].mismatches, []);
    assert_eq!(report.cases[0].verdict, TestVerdict::Pass);
    assert_eq!(report.cases[0].steps, ["classify", "call", "out"]);
    assert_eq!(ports.tools.0.load(Ordering::SeqCst), 0);
    assert_eq!(ports.agents.0.load(Ordering::SeqCst), 0);
    assert_eq!(home.live_counts(), before);
}

// Given a decision step and a case without a fixture for it, and a case whose expectation is wrong
// When they run
// Then the first fails as fixture_missing at that step, the second fails naming expected and got
#[test]
fn test_cases_report_a_missing_fixture_and_a_wrong_expectation() {
    let home = home();
    home.install_note();
    ports(&home);
    let card = home.proposed(&triage_workflow("triage"));
    let report = home.test_cases(
        &card,
        &[
            test_case("sans réponse", json!({}), json!({})),
            test_case(
                "à tort",
                json!({"triage": "first"}),
                json!({"outputs": {"urgent": false}}),
            ),
            test_case(
                "état",
                json!({"triage": "first"}),
                json!({"state": "failed"}),
            ),
        ],
    );
    assert_eq!((report.passed, report.failed), (0, 3));
    let missing = &report.cases[0];
    assert_eq!(missing.verdict, TestVerdict::Fail);
    assert_eq!(missing.mismatches[0].code, "fixture_missing");
    assert_eq!(missing.mismatches[0].path, "fixtures/triage");
    assert_eq!(missing.steps, ["triage"]);
    let wrong = &report.cases[1].mismatches[0];
    assert_eq!(
        (
            wrong.code.as_str(),
            wrong.path.as_str(),
            wrong.expected.as_deref(),
            wrong.got.as_deref()
        ),
        ("output", "outputs/urgent", Some("false"), Some("true"))
    );
    let state = &report.cases[2].mismatches[0];
    assert_eq!(
        (state.expected.as_deref(), state.got.as_deref()),
        (Some("failed"), Some("succeeded"))
    );
}

// Given an ask, a task creation and a called workflow
// When cases answer the ask with an option, with a refusal, and give the child's outputs
// Then each takes its arm, the created task is compared with title, assignee and category, and a
//   decision that is not offered or an invalid event is a failed case, never a run
#[test]
fn test_cases_cover_ask_call_tasks_and_invalid_events() {
    let home = home();
    home.install_note();
    ports(&home);
    home.activate(&json!({
        "lang": 1, "kind": "workflow", "id": "child", "persona": "budget", "mode": "parallel",
        "sensitivity": "private", "inputs": [], "subscribe": [], "limits": {"allowance_s": 60},
        "callable": {
            "description": "Renvoie un total.",
            "input": {"type": "object", "properties": {}},
            "allow": ["budget"]
        },
        "outputs": {"total": {"type": "integer"}},
        "steps": [{"id": "sum", "output": {"total": "1"}}]
    }));
    let card = home.proposed(&note_workflow(
        "parent",
        json!({"answer": {"type": "string"}, "total": {"type": "integer"}}),
        json!([
            {"id": "make", "task": {"create": {
                "assignee": "owner", "title": "event.payload.text", "category": "notes", "data": {}
            }}},
            {"id": "confirm", "ask": {
                "context": "event.payload.text",
                "options": ["yes", "no"],
                "on_answer": {
                    "yes": [{"id": "yes_out", "output": {"answer": "'yes'"}}],
                    "no": [{"id": "no_out", "output": {"answer": "'no'"}}]
                },
                "on_refused": [{"id": "refused_out", "output": {"answer": "'refused'"}}]
            }},
            {"id": "sub", "call": {"workflow": "child", "arguments": {}}},
            {"id": "keep", "output": {"total": "sub.outputs.total"}}
        ]),
    ));
    let tasks = json!({"tasks": [{"title": "bonjour", "assignee": "owner", "category": "notes"}]});
    let expect = |answer: &str| {
        let mut expect = tasks.clone();
        expect["outputs"] = json!({"answer": answer, "total": 7});
        expect
    };
    let mut bad_event = test_case("événement", json!({}), json!({}));
    bad_event.event.payload = json!({"text": 3});
    let report = home.test_cases(
        &card,
        &[
            test_case(
                "oui",
                json!({"confirm": "yes", "sub": {"total": 7}}),
                expect("yes"),
            ),
            test_case(
                "non",
                json!({"confirm": "no", "sub": {"total": 7}}),
                expect("no"),
            ),
            test_case(
                "refus",
                json!({"confirm": null, "sub": {"total": 7}}),
                expect("refused"),
            ),
            test_case(
                "tâche",
                json!({"confirm": "yes", "sub": {"total": 7}}),
                json!({"tasks": []}),
            ),
            test_case(
                "hors offre",
                json!({"confirm": "maybe", "sub": {"total": 7}}),
                json!({}),
            ),
            test_case(
                "forme",
                json!({"confirm": 3, "sub": {"total": 7}}),
                json!({}),
            ),
            bad_event,
        ],
    );
    let verdicts: Vec<_> = report.cases.iter().map(|case| case.verdict).collect();
    use TestVerdict::{Fail, Pass};
    assert_eq!(
        verdicts,
        [Pass, Pass, Pass, Fail, Fail, Fail, Fail],
        "{report:#?}"
    );
    assert_eq!(report.cases[3].mismatches[0].code, "task");
    assert_eq!(report.cases[4].mismatches[0].code, "fixture_invalid");
    assert_eq!(report.cases[4].mismatches[0].path, "fixtures/confirm");
    assert_eq!(report.cases[5].mismatches[0].code, "fixture_invalid");
    assert_eq!(report.cases[6].mismatches[0].code, "event");
}

// Given a proposal whose owner picks one item of a computed list
// When its cases give a number of the list, `null`, a number outside it, or a word
// Then the first two run their arm and the others fail as fixture_invalid at that step
#[test]
fn test_cases_pick_an_item_by_its_number() {
    let home = home();
    home.install_note();
    ports(&home);
    let card = home.proposed(&crate::engine::runs::tests::choose::choose_workflow());
    let cars = json!({"cars": [{"name": "A", "price": 1, "seller": "x"}, {"name": "B", "price": 2, "seller": "y"}]});
    let case = |answer: Value, expect: Value| {
        test_case("c", json!({"tri": cars.clone(), "which": answer}), expect)
    };
    let report = home.test_cases(
        &card,
        &[
            case(json!(2), json!({"outputs": {"chosen": "y", "price": 2}})),
            case(Value::Null, json!({"outputs": {"chosen": "aucune"}})),
            case(json!(3), json!({})),
            case(json!("1"), json!({})),
            case(json!(0), json!({})),
        ],
    );
    let verdicts: Vec<_> = report.cases.iter().map(|case| case.verdict).collect();
    use TestVerdict::{Fail, Pass};
    assert_eq!(verdicts, [Pass, Pass, Fail, Fail, Fail], "{report:#?}");
    for case in &report.cases[2..] {
        assert_eq!(case.mismatches[0].code, "fixture_invalid", "{case:#?}");
        assert_eq!(case.mismatches[0].path, "fixtures/which");
    }
}

// Given a pending modification of an active workflow
// When its cases run, and when too many, none, an answered card or a missing card is named
// Then the modification is tested on its proposed version, and the others are refused
#[test]
fn test_cases_support_a_modification_and_refuse_a_bad_request() {
    let home = home();
    home.install_note();
    ports(&home);
    home.activate(&triage_workflow("triage"));
    let mut changed = triage_workflow("triage");
    changed["steps"][0]["decide"]["answers"]["first"] =
        json!([{"id": "first_out", "output": {"urgent": "False"}}]);
    let card = home.proposed(&changed);
    let report = home.test_cases(
        &card,
        &[test_case(
            "p",
            json!({"triage": "first"}),
            json!({"outputs": {"urgent": false}}),
        )],
    );
    assert_eq!(report.passed, 1);

    let case = test_case("p", json!({"triage": "first"}), json!({}));
    let run = |id: &str, cases: &[TestCase]| home.rt.block_on(home.engine.test_proposal(id, cases));
    assert!(matches!(run(&card.id, &[]), Err(EngineError::Invalid(_))));
    assert!(matches!(
        run(&card.id, &vec![case.clone(); 21]),
        Err(EngineError::Invalid(_))
    ));
    assert_eq!(
        run("nope", std::slice::from_ref(&case)).unwrap(),
        TestCasesOutcome::MissingCard
    );
    home.answer(&card, "refuse");
    let after = run(&card.id, &[case]).unwrap();
    assert!(
        matches!(after, TestCasesOutcome::NotPending { .. }),
        "{after:?}"
    );
}

fn tested(
    home: &Home,
    card: &CardItem,
    cases: &[TestCase],
) -> Result<TestCasesOutcome, EngineError> {
    home.rt.block_on(home.engine.test_proposal(&card.id, cases))
}

// Given a test run already holding the engine's single test slot
// When another run is asked for, whether with cases or as a re-run
// Then it is refused as busy before any snapshot is read, and runs once the slot is free
#[test]
fn test_cases_share_one_slot_inside_the_engine() {
    let home = home();
    home.install_note();
    ports(&home);
    let card = home.proposed(&triage_workflow("triage"));
    let cases = [test_case("a", json!({"triage": "first"}), json!({}))];
    let slot = Arc::clone(&home.engine.test_runs)
        .try_acquire_owned()
        .unwrap();
    assert_eq!(
        tested(&home, &card, &cases).unwrap(),
        TestCasesOutcome::Busy
    );
    assert_eq!(
        home.rt
            .block_on(home.engine.rerun_test_cases(&card.id))
            .unwrap(),
        TestCasesOutcome::Busy
    );
    drop(slot);
    ran(tested(&home, &card, &cases).unwrap());
}

// Given a case whose event time is before 1970, next to a valid case
// When the batch runs
// Then only that case fails, as an `event` mismatch; the batch is not an error
#[test]
fn test_cases_fail_an_event_before_1970_as_an_event_mismatch() {
    let home = home();
    home.install_note();
    ports(&home);
    let card = home.proposed(&triage_workflow("triage"));
    let mut old = test_case("ancien", json!({"triage": "first"}), json!({}));
    old.event.occurred = Some("1969-12-31T23:59:59Z".into());
    let good = test_case("bon", json!({"triage": "first"}), json!({}));
    let report = home.test_cases(&card, &[old, good]);
    assert_eq!((report.passed, report.failed), (1, 1), "{report:#?}");
    assert_eq!(report.cases[0].mismatches[0].code, "event");
}

// Given a name of 121 characters, or an expected state that no run has
// When the cases are asked for
// Then the request is invalid and nothing runs; 120 characters is accepted
#[test]
fn test_cases_bound_the_name_and_know_the_run_states() {
    let home = home();
    home.install_note();
    ports(&home);
    let card = home.proposed(&triage_workflow("triage"));
    let named = |name: String| test_case(&name, json!({"triage": "first"}), json!({}));
    for case in [
        named("é".repeat(121)),
        test_case("état", json!({"triage": "first"}), json!({"state": "done"})),
    ] {
        assert!(
            matches!(tested(&home, &card, &[case]), Err(EngineError::Invalid(_))),
            "refused"
        );
    }
    home.test_cases(&card, &[named("é".repeat(120))]);
}

// Given outputs expected as 1.0 and 2 where the run produced the integer 1
// When the case runs
// Then 1 equals 1.0 by value and only the real difference is reported
#[test]
fn test_cases_compare_numbers_by_value() {
    let home = home();
    home.install_note();
    ports(&home);
    let card = home.proposed(&note_workflow(
        "count",
        json!({"n": {"type": "integer"}, "m": {"type": "integer"}}),
        json!([{"id": "emit", "output": {"n": "1", "m": "1"}}]),
    ));
    let report = home.test_cases(
        &card,
        &[test_case(
            "valeur",
            json!({}),
            json!({"outputs": {"n": 1.0, "m": 2}}),
        )],
    );
    let found = &report.cases[0].mismatches;
    assert_eq!(found.len(), 1, "{report:#?}");
    assert_eq!(found[0].path, "outputs/m");
}

// Given fixtures keyed by a step that does not exist, next to a real one
// When the case runs
// Then it still passes and the report lists the stray key as an unused_fixture warning
#[test]
fn test_cases_warn_about_fixtures_for_unknown_steps() {
    let home = home();
    home.install_note();
    ports(&home);
    let card = home.proposed(&triage_workflow("triage"));
    let report = home.test_cases(
        &card,
        &[test_case(
            "fautif",
            json!({"triage": "first", "triege": "second"}),
            json!({}),
        )],
    );
    let case = &report.cases[0];
    assert_eq!(case.verdict, TestVerdict::Pass, "{report:#?}");
    assert_eq!(case.warnings.len(), 1);
    assert_eq!(case.warnings[0].code, "unused_fixture");
    assert_eq!(case.warnings[0].path, "fixtures/triege");
}

// Given a decision answered with a branch it does not list
// When the case runs
// Then it fails as fixture_invalid at that step, not as a failed run
#[test]
fn test_cases_refuse_a_decide_fixture_outside_the_answers() {
    let home = home();
    home.install_note();
    ports(&home);
    let card = home.proposed(&triage_workflow("triage"));
    let report = home.test_cases(
        &card,
        &[test_case(
            "hors liste",
            json!({"triage": "third"}),
            json!({}),
        )],
    );
    let found = &report.cases[0].mismatches[0];
    assert_eq!(
        (found.code.as_str(), found.path.as_str()),
        ("fixture_invalid", "fixtures/triage")
    );
}

// Given a proposal no case has run on, then one run of two cases
// When the owner re-runs the kept cases
// Then without a first run the outcome says no cases are kept; after it, the same cases run again
#[test]
fn test_cases_are_kept_and_can_be_rerun_exactly() {
    let home = home();
    home.install_note();
    ports(&home);
    let card = home.proposed(&triage_workflow("triage"));
    assert_eq!(
        home.rt
            .block_on(home.engine.rerun_test_cases(&card.id))
            .unwrap(),
        TestCasesOutcome::NoKeptCases
    );
    let first = home.test_cases(
        &card,
        &[
            test_case(
                "a",
                json!({"triage": "first"}),
                json!({"outputs": {"urgent": true}}),
            ),
            test_case(
                "b",
                json!({"triage": "second"}),
                json!({"outputs": {"urgent": true}}),
            ),
        ],
    );
    let again = ran(home
        .rt
        .block_on(home.engine.rerun_test_cases(&card.id))
        .unwrap());
    assert_eq!(again.cases, first.cases);
    assert_eq!((again.passed, again.failed), (1, 1));
}

// Given a workflow with one event whose run was erased by the retention purge and one recent
// When a modification is previewed, then again once both are erased
// Then the recent event is replayed and the older history said to be left out, and with nothing
//   left the preview answers that there is no history, as for a workflow that never ran
#[test]
fn simulation_passes_over_the_events_the_retention_purge_erased() {
    let home = home();
    home.activate(&definition("matin", "dates.hour(now) < 12"));
    let card = home.proposed(&definition("matin", "dates.hour(now) < 11"));
    let old = home.admit(
        "e1",
        "demo.reading@1",
        "2026-12-08T09:00:00+01:00",
        &json!({"kwh": 1}),
        &[("matin", 1)],
    );
    let recent = home.admit(
        "e2",
        "demo.reading@1",
        "2026-12-09T09:00:00+01:00",
        &json!({"kwh": 2}),
        &[("matin", 1)],
    );
    let erase = |id: i64| {
        home.execute(format!(
            "UPDATE event SET payload=NULL WHERE admission_id={id};
             INSERT INTO run_erasure SELECT id,1 FROM run WHERE event_admission_id={id};"
        ));
    };
    erase(old);
    let shown = preview(home.replay(&card, 10));
    assert_eq!(shown.events.len(), 1);
    assert_eq!(shown.events[0].admission_id, recent);
    assert!(shown.history_truncated);
    erase(recent);
    assert!(matches!(
        home.replay(&card, 10),
        ReplayOutcome::NoHistory { .. }
    ));
}

// Given a modification that offers the tasks a loop over the note's items just made
// When it is replayed over a note with no item, and over one with an item
// Then an empty list goes on through « aucun » as the real run would, and only a list asks
#[test]
fn simulation_replay_of_a_list_to_choose_from_asks_only_when_it_has_items() {
    for (items, asked) in [(vec![], false), (vec!["a".to_owned()], true)] {
        let home = home();
        home.install_note();
        home.activate(&note_echo("matin"));
        home.run_note_items("matin", "R-1", "liste", Some(items));
        let candidate = note_workflow(
            "matin",
            json!({"ok": {"type": "boolean"}}),
            json!([{"id": "guard", "if": "is_set(event.payload.items)",
                "then": [
                    {"id": "each", "loop": {"over": "event.payload.items", "max": 3, "as": "item", "do": [
                        {"id": "made", "task": {"create": {"assignee": "owner", "title": "item", "category": "notes", "data": {}}}}
                    ]}},
                    {"id": "which", "ask": {"context": "'?'", "choose": {"from": "made", "title": "task_id"},
                        "on_answer": {"chosen": [{"id": "taken", "output": {"ok": "True"}}]},
                        "on_refused": [{"id": "none_taken", "output": {"ok": "False"}}]}}
                ],
                "else": [{"id": "no_items", "output": {"ok": "False"}}]}]),
        );
        let card = home.proposed(&candidate);
        let report = preview(home.replay(&card, 10));
        let expected = if asked {
            ReplayEventOutcome::WouldAsk {
                step_id: "which".into(),
                options: vec!["un élément de la liste".into(), "aucun".into()],
            }
        } else {
            ReplayEventOutcome::Completed
        };
        assert_eq!(report.events[0].outcome, expected);
        if !asked {
            assert_eq!(report.events[0].outputs.len(), 1, "{report:#?}");
        }
    }
}
