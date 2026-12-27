//! The example the tests run on: three tasks, two reading workflows with the one event that runs
//! both, and a sample invoice kind a proposed workflow may subscribe to. Its events come in
//! through the owner's note source, one the driver claims.

#![allow(clippy::disallowed_types, clippy::disallowed_macros)]

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use assistant_core::kanban::{Assignee, Creator, TaskKind, TaskState, task::Task};
use assistant_core::time::instant;
use rusqlite::{Transaction, params};
use serde_json::{Value, json};

use crate::admission::ParsedEvent;
use crate::cards::CardRules;
use crate::engine::EngineError;
use crate::kanban::{CreateResult, CreateTask};
use crate::notes::SOURCE;
use crate::ports::clock::{Clock, Wait};
use crate::store::Store;
use crate::store::admission::{Policy, SourceProof};
use crate::store::definitions::StoredDefinition;
use crate::workers::drive::{self, BeforeFinish};

/// The label every sample task carries.
pub const TASK_LABEL: &str = "démo";
/// The label of every task made from a sample invoice.
pub const INVOICE_LABEL: &str = "facture d’exemple (synthétique)";
/// The reading workflows' ids, in claim order.
pub const WORKFLOWS: [&str; 2] = ["demo-releve-matin", "demo-releve-weekend"];

/// A meter reading taken on Monday 2026-12-07 at 09:30 in Paris.
const READING: &str = r#"{"id":"demo-reading-2026-12-07","kind":"demo.reading@1","occurred":"2026-12-07T08:30:00Z","payload":{"demo":true,"meter":"compteur EDF","kwh":4213}}"#;

/// What one seeding added.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Report {
    pub tasks_created: usize,
    pub workflows_created: usize,
    pub events_admitted: usize,
    pub runs_finished: u64,
}

/// One sample invoice, the event a workflow on `demo.invoice@1` receives.
#[derive(Clone, Debug)]
pub struct SampleInvoice {
    pub reference: String,
    pub supplier: String,
    pub amount_cents: i64,
}

impl SampleInvoice {
    pub(crate) fn event(&self) -> Vec<u8> {
        let Self {
            reference,
            supplier,
            amount_cents,
        } = self;
        let subject = format!(
            "Facture {reference} — {supplier}, {},{:02} €",
            amount_cents / 100,
            amount_cents % 100
        );
        json!({
            "id": format!("demo-invoice:{reference}"),
            "kind": "demo.invoice@1",
            "occurred": "2026-12-01T00:00:00Z",
            "payload": {"reference": reference, "supplier": supplier, "amount_cents": amount_cents,
                "issued_on": "2026-12-01", "subject": subject, "synthetic": true}
        })
        .to_string()
        .into_bytes()
    }
}

/// What submitting a sample invoice did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Submitted {
    Admitted {
        admission_id: i64,
        runs_finished: u64,
    },
    Duplicate {
        admission_id: i64,
        runs_finished: u64,
    },
    Conflict,
}

/// A reading workflow: one `output` step whose expression reads only the event's time.
pub fn reading_workflow(id: &str, step: &str, output: &str, expression: &str) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget", "mode": "parallel",
        "sensitivity": "private", "inputs": [], "subscribe": [{"event": "demo.reading@1"}],
        "limits": {"allowance_s": 60}, "outputs": {output: {"type": "boolean"}},
        "steps": [{"id": step, "output": {output: expression}}]
    })
}

pub fn workflows() -> Vec<Value> {
    vec![
        reading_workflow(
            WORKFLOWS[0],
            "morning_check",
            "morning",
            "dates.hour(now) < 12",
        ),
        reading_workflow(
            WORKFLOWS[1],
            "weekend_check",
            "weekend",
            "dates.weekday(now) >= 5",
        ),
    ]
}

/// Adds the sample tasks, kinds and reading workflows that are not there yet, as of `now`, into
/// `engine_db`, admits the reading and drains it.
pub async fn seed(engine_db: &Path, now: SystemTime) -> Result<Report, EngineError> {
    seed_with(engine_db, now, workflows(), None).await
}

pub(crate) async fn seed_with(
    engine_db: &Path,
    now: SystemTime,
    definitions: Vec<Value>,
    before_finish: Option<&BeforeFinish>,
) -> Result<Report, EngineError> {
    let store = Store::open(engine_db)?;
    let report = seed_store(&store, now, definitions, before_finish).await;
    store.close();
    report
}

async fn seed_store(
    store: &Store,
    now: SystemTime,
    definitions: Vec<Value>,
    before_finish: Option<&BeforeFinish>,
) -> Result<Report, EngineError> {
    let mut report = Report {
        tasks_created: seed_tasks(store, now).await?,
        workflows_created: store.install_sample(definitions).await?,
        ..Report::default()
    };
    let clock: Arc<dyn Clock> = Arc::new(SeedClock(now));
    let admitted = store
        .admit_sample(parsed(READING.as_bytes())?, clock.clone())
        .await?;
    if let assistant_api::input::Admission::Admitted { .. } = admitted {
        report.events_admitted = 1;
    }
    let rules = CardRules {
        quiet: assistant_core::time::quiet::DEFAULT,
        zone: Arc::new(assistant_core::time::zone::PARIS),
    };
    report.runs_finished = drive::drain(
        store,
        clock,
        Default::default(),
        &drive::EVENT_SOURCES,
        &rules,
        before_finish,
        None,
    )
    .await?;
    Ok(report)
}

async fn seed_tasks(store: &Store, now: SystemTime) -> Result<usize, EngineError> {
    let workflow = Creator::Workflow {
        linked_persona: "budget".into(),
    };
    let shopper = Creator::Persona("shopper".into());
    let tasks = [
        (
            "demo-task-edf",
            "Payer la facture EDF de décembre (82,00 €)",
            "Facture reçue par mail, échéance dans trois jours.",
            "factures",
            workflow,
            Assignee::Owner,
            Some(3),
        ),
        (
            "demo-task-insurance",
            "Renouveler l’assurance habitation",
            "Comparer deux devis avant la fin du mois.",
            "maison",
            Creator::Owner,
            Assignee::Owner,
            Some(20),
        ),
        (
            "demo-task-parcel",
            "Suivre le colis de la commande Fnac",
            "Le transporteur n’a pas encore donné de date de livraison.",
            "achats",
            shopper,
            Assignee::Persona("shopper".into()),
            None,
        ),
    ];
    let mut created = 0;
    for (id, title, description, category, creator, assignee, due_in_days) in tasks {
        let due_at_ms = due_in_days
            .and_then(|days| instant::since_epoch_ms(now + Duration::from_secs(days * 24 * 3600)));
        let task = Task {
            id: id.into(),
            title: title.into(),
            description: description.into(),
            kind: TaskKind::Task,
            category: category.into(),
            state: TaskState::Todo,
            assignee,
            creator: creator.clone(),
            parent: None,
            required_rights: vec![],
            due_at_ms,
            expires_at_ms: None,
            data: Some(json!({"demo": true})),
            source_label: Some(TASK_LABEL.into()),
            result: None,
            evidence: vec![],
            waiting_for: None,
            block_reason: None,
            wake_reason: None,
            lock: None,
            last_lock_generation: 0,
            ever_terminal: false,
            revision: 0,
        };
        let request = CreateTask {
            task,
            creator,
            coordinator: "coordinator".into(),
            incident: None,
            result_request: false,
            after: vec![],
        };
        if let CreateResult::Created = store.create_task(request).await? {
            created += 1;
        }
    }
    Ok(created)
}

/// Wall time fixed at the seeding instant, so a claim taken while seeding never expires under
/// it; elapsed time is real.
struct SeedClock(SystemTime);

fn due(due: bool) -> Wait<'static> {
    if due {
        Box::pin(std::future::ready(()))
    } else {
        Box::pin(std::future::pending())
    }
}

impl Clock for SeedClock {
    fn now(&self) -> SystemTime {
        self.0
    }
    fn wait_until(&self, deadline: SystemTime) -> Wait<'_> {
        due(deadline <= self.0)
    }
    fn monotonic_now(&self) -> Instant {
        Instant::now()
    }
    fn wait_until_monotonic(&self, deadline: Instant) -> Wait<'_> {
        due(deadline <= Instant::now())
    }
}

pub(crate) fn parsed(event: &[u8]) -> Result<ParsedEvent, EngineError> {
    ParsedEvent::parse(event).map_err(|_| EngineError::Store("a sample event did not parse".into()))
}

struct SamplePolicy;

impl Policy for SamplePolicy {
    fn recheck(&self, _: &Transaction<'_>, proof: &SourceProof, _: i64) -> rusqlite::Result<bool> {
        Ok(proof.is_internal(SOURCE))
    }
    fn accepts_new(
        &self,
        _: &Transaction<'_>,
        _: &str,
        _: &ParsedEvent,
        _: i64,
    ) -> rusqlite::Result<Vec<String>> {
        Ok(vec![])
    }
}

impl Store {
    /// The source, both event kinds and `definitions` enabled at version 1, each subscribed to
    /// the reading; returns how many workflows it created.
    async fn install_sample(
        &self,
        definitions: Vec<Value>,
    ) -> Result<usize, crate::store::StoreError> {
        let stored = |id: &str, value: &Value| StoredDefinition::of(id, value).unwrap();
        let reading = stored(
            "demo.reading",
            &json!({"lang": 1, "kind": "event_kind", "id": "demo.reading", "version": 1, "demo": true}),
        );
        let invoice = stored(
            "demo.invoice",
            &json!({"lang": 1, "kind": "event_kind", "id": "demo.invoice", "version": 1,
            "synthetic": true, "label": INVOICE_LABEL, "payload": {
                "type": "object", "additionalProperties": false,
                "required": ["reference", "supplier", "amount_cents", "issued_on", "subject", "synthetic"],
                "properties": {
                    "reference": {"type": "string", "minLength": 1, "maxLength": 40},
                    "supplier": {"type": "string", "minLength": 1, "maxLength": 80},
                    "amount_cents": {"type": "integer", "minimum": 1, "maximum": 100_000_000},
                    "issued_on": {"type": "string", "format": "date"},
                    "subject": {"type": "string", "minLength": 1, "maxLength": 160},
                    "synthetic": {"type": "boolean"}
                }
            }}),
        );
        let workflows: Vec<(String, StoredDefinition)> = definitions
            .iter()
            .map(|value| {
                let persona = value["persona"].as_str().unwrap().to_owned();
                (persona, stored(value["id"].as_str().unwrap(), value))
            })
            .collect();
        self.write(move |tx| {
            tx.execute(
                "INSERT INTO source(id,kind) VALUES (?1,'owner') ON CONFLICT(id) DO NOTHING",
                [SOURCE],
            )?;
            for kind in [&reading, &invoice] {
                tx.execute(
                    "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
                     VALUES ('event_kind',?1,1,?2,?3) ON CONFLICT DO NOTHING",
                    params![kind.id, kind.hash, kind.text],
                )?;
            }
            let mut created = 0;
            for (persona, definition) in &workflows {
                tx.execute(
                    "INSERT INTO persona(id,state) VALUES (?1,'enabled') ON CONFLICT(id) DO NOTHING",
                    [persona],
                )?;
                tx.execute(
                    "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
                     VALUES ('workflow',?1,1,?2,?3) ON CONFLICT DO NOTHING",
                    params![definition.id, definition.hash, definition.text],
                )?;
                created += tx.execute(
                    "INSERT INTO workflow(id,persona_id,mode,state,active_version) VALUES (?1,?2,'parallel','enabled',1)
                     ON CONFLICT(id) DO NOTHING",
                    params![definition.id, persona],
                )?;
                tx.execute(
                    "INSERT INTO subscription(workflow_id,kind,kind_version) VALUES (?1,'demo.reading',1)
                     ON CONFLICT DO NOTHING",
                    [&definition.id],
                )?;
            }
            Ok(created)
        })
        .await
    }

    pub(crate) async fn admit_sample(
        &self,
        event: ParsedEvent,
        clock: Arc<dyn Clock>,
    ) -> Result<assistant_api::input::Admission<String>, EngineError> {
        let proof = SourceProof::internal(SOURCE);
        Ok(self
            .admit_one(proof, event, clock, Arc::new(SamplePolicy))
            .await?)
    }
}

/// One run as a test reads it after reopening the file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunRow {
    pub run_id: String,
    pub workflow_id: String,
    pub state: String,
    pub event_admission_id: Option<i64>,
    /// The run's pinned version equals its workflow's active version.
    pub pinned_active: bool,
    pub failure_streak: i64,
    /// `(node_id, iteration, result)` of every committed node.
    pub node_results: Vec<(String, i64, String)>,
    /// `(name, value, triggering_time)` of every output row.
    pub outputs: Vec<(String, String, i64)>,
    pub claimed: bool,
}

/// Every run with its node results and outputs, in run id order.
pub fn runs(path: &Path) -> Vec<RunRow> {
    let reader = crate::store::open_writer(path).unwrap();
    let mut statement = reader
        .prepare(
            "SELECT r.id,r.workflow_id,r.state,r.event_admission_id,r.definition_version IS w.active_version,
                    w.failure_streak,r.claim_owner IS NOT NULL
             FROM run r JOIN workflow w ON w.id=r.workflow_id ORDER BY r.id",
        )
        .unwrap();
    let mut rows: Vec<RunRow> = statement
        .query_map([], |r| {
            Ok(RunRow {
                run_id: r.get(0)?,
                workflow_id: r.get(1)?,
                state: r.get(2)?,
                event_admission_id: r.get(3)?,
                pinned_active: r.get(4)?,
                failure_streak: r.get(5)?,
                node_results: vec![],
                outputs: vec![],
                claimed: r.get(6)?,
            })
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    for row in &mut rows {
        row.node_results = reader
            .prepare("SELECT node_id,iteration,result FROM node_result WHERE run_id=?1 ORDER BY node_id,iteration")
            .unwrap()
            .query_map([&row.run_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        row.outputs = reader
            .prepare("SELECT name,value,triggering_time FROM output WHERE run_id=?1 ORDER BY name")
            .unwrap()
            .query_map([&row.run_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    #[tokio::test]
    async fn a_failing_workflow_does_not_block_its_sibling() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.db");
        // Checks as a boolean, then divides by zero when it runs; claimed first by id order.
        let failing = reading_workflow("demo-a-fails", "divide", "ok", "1 // 0 == 0");
        // 2026-12-09 10:00 in Paris.
        let now = UNIX_EPOCH + Duration::from_secs(1_796_806_800);
        let definitions = vec![failing, workflows().remove(1)];
        let report = seed_with(&path, now, definitions, None).await.unwrap();
        assert_eq!(report.runs_finished, 2);
        let [failed, sibling] = <[_; 2]>::try_from(runs(&path)).unwrap();
        assert_eq!(failed.workflow_id, "demo-a-fails");
        assert_eq!(failed.state, "failed");
        assert_eq!(failed.failure_streak, 1);
        assert!(failed.node_results.is_empty() && failed.outputs.is_empty());
        assert_eq!(sibling.workflow_id, WORKFLOWS[1]);
        assert_eq!(sibling.state, "succeeded");
        assert_eq!(sibling.failure_streak, 0);
        assert_eq!(sibling.outputs.len(), 1);
    }

    // Given one event two workflows subscribe to
    // When the drain stops before the first run is finished, then the sample is seeded again
    //   while that run's claim still holds and once it expired
    // Then the sibling runs at once, and the stopped run finishes without running its step again
    #[tokio::test]
    async fn a_stopped_run_holds_back_no_sibling_and_resumes_without_a_second_step() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.db");
        let now = UNIX_EPOCH + Duration::from_secs(1_796_806_800);
        let stop = |run: &str| !run.ends_with(WORKFLOWS[0]);
        seed_with(&path, now, workflows(), Some(&stop))
            .await
            .unwrap();
        let [first, second] = <[_; 2]>::try_from(runs(&path)).unwrap();
        assert_eq!((first.state.as_str(), first.claimed), ("running", true));
        assert_eq!((first.node_results.len(), first.outputs.len()), (1, 1));
        assert_eq!((second.state.as_str(), second.claimed), ("queued", false));

        let early = seed(&path, now + Duration::from_secs(30)).await.unwrap();
        assert_eq!(early.runs_finished, 1);
        let [held, sibling] = <[_; 2]>::try_from(runs(&path)).unwrap();
        assert_eq!(held, first);
        assert_eq!(sibling.state, "succeeded");

        let late = seed(&path, now + Duration::from_secs(120)).await.unwrap();
        assert_eq!(late.runs_finished, 1);
        let [finished, unchanged] = <[_; 2]>::try_from(runs(&path)).unwrap();
        assert_eq!(finished.state, "succeeded");
        assert_eq!(finished.node_results, first.node_results);
        assert_eq!(finished.outputs, first.outputs);
        assert_eq!(unchanged, sibling);
    }
}
