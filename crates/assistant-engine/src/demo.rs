//! Demonstration data for a home the owner marked as a demo: a few tasks and one pending card,
//! written through the store's own task and card operations so every rule they enforce applies,
//! and two workflows with the one event that runs both ([`workflows`]). Every record says it is
//! a demonstration (`source_label`, data, or a `demo` id), and seeding twice adds nothing.
//!
//! Seeding is its own entry, apart from the read-only [`Engine`] handle: it checks the demo
//! marker beside engine.db before opening anything, and then takes the store's writer lock, so
//! it is refused while a server holds that engine.db.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use assistant_core::kanban::{Assignee, Creator, TaskKind, TaskState, task::Task};
use assistant_core::time::{quiet::DEFAULT, zone::PARIS};
use serde_json::json;

use crate::cards::{self, CreateOutcome, NewCard, Subject};
#[cfg(doc)]
use crate::engine::Engine;
use crate::engine::EngineError;
use crate::store::Store;

/// The file that marks the folder of an engine.db as a demo home.
pub const MARKER: &str = "demo-home";

/// The demo marker of `engine_db`: [`MARKER`] in the same folder.
pub fn marker(engine_db: &Path) -> PathBuf {
    engine_db.with_file_name(MARKER)
}
use crate::kanban::{CreateResult, CreateTask};

pub mod workflows;

/// The label every demonstration task carries.
pub const DEMO_LABEL: &str = "démo";

/// The persona that coordinates the demonstration's personas.
const COORDINATOR: &str = "coordinator";

/// What one seeding added; all zero on a second run.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DemoReport {
    pub tasks_created: usize,
    pub cards_created: usize,
    pub workflows_created: usize,
    pub events_admitted: usize,
    /// Runs this seeding finished, including one a stopped seeding left unfinished.
    pub runs_finished: usize,
}

struct DemoTask {
    id: &'static str,
    title: &'static str,
    description: &'static str,
    category: &'static str,
    creator: Creator,
    assignee: Assignee,
    due_in_days: Option<u64>,
}

fn tasks() -> Vec<DemoTask> {
    vec![
        DemoTask {
            id: "demo-task-edf",
            title: "Payer la facture EDF de décembre (82,00 €)",
            description: "Facture reçue par mail, échéance dans trois jours.",
            category: "factures",
            creator: Creator::Workflow {
                linked_persona: "budget".into(),
            },
            assignee: Assignee::Owner,
            due_in_days: Some(3),
        },
        DemoTask {
            id: "demo-task-insurance",
            title: "Renouveler l’assurance habitation",
            description: "Comparer deux devis avant la fin du mois.",
            category: "maison",
            creator: Creator::Owner,
            assignee: Assignee::Owner,
            due_in_days: Some(20),
        },
        DemoTask {
            id: "demo-task-parcel",
            title: "Suivre le colis de la commande Fnac",
            description: "Le transporteur n’a pas encore donné de date de livraison.",
            category: "achats",
            creator: Creator::Persona("shopper".into()),
            assignee: Assignee::Persona("shopper".into()),
            due_in_days: None,
        },
    ]
}

fn millis(at: SystemTime) -> Result<i64, EngineError> {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .ok_or_else(|| EngineError::Store("the clock is out of range".into()))
}

/// Add the demonstration tasks and card that are not there yet, as of `now`, into `engine_db`.
///
/// Refused, with nothing opened or written, when [`marker`] is missing; refused with
/// [`EngineError::InUse`] while another process holds `engine_db`.
pub async fn seed(engine_db: &Path, now: SystemTime) -> Result<DemoReport, EngineError> {
    seed_with(engine_db, now, None).await
}

/// [`seed`], calling `before_finish` with each run id just before the run is finished.
pub(crate) async fn seed_with(
    engine_db: &Path,
    now: SystemTime,
    before_finish: Option<&workflows::BeforeFinish>,
) -> Result<DemoReport, EngineError> {
    if !marker(engine_db).is_file() {
        return Err(EngineError::NotDemo(
            engine_db
                .parent()
                .unwrap_or(engine_db)
                .display()
                .to_string(),
        ));
    }
    let store = Store::open(engine_db)?;
    let report = seed_store(&store, now, before_finish).await;
    store.close();
    report
}

async fn seed_store(
    store: &Store,
    now: SystemTime,
    before_finish: Option<&workflows::BeforeFinish>,
) -> Result<DemoReport, EngineError> {
    let mut report = DemoReport::default();
    for demo in tasks() {
        let due_at_ms = demo
            .due_in_days
            .map(|days| millis(now + Duration::from_secs(days * 24 * 3600)))
            .transpose()?;
        let task = Task {
            id: demo.id.into(),
            title: demo.title.into(),
            description: demo.description.into(),
            kind: TaskKind::Task,
            category: demo.category.into(),
            state: TaskState::Todo,
            assignee: demo.assignee,
            creator: demo.creator.clone(),
            parent: None,
            required_rights: vec![],
            due_at_ms,
            expires_at_ms: None,
            data: Some(json!({"demo": true})),
            source_label: Some(DEMO_LABEL.into()),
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
        let created = store
            .create_task(CreateTask {
                task,
                creator: demo.creator,
                coordinator: COORDINATOR.into(),
                incident: None,
            })
            .await?;
        match created {
            CreateResult::Created => report.tasks_created += 1,
            CreateResult::DuplicateId => {}
            other => {
                return Err(EngineError::Store(format!(
                    "demonstration task {} refused: {other:?}",
                    demo.id
                )));
            }
        }
    }
    let definition = json!({
        "demo": true,
        "id": "demo-factures-edf",
        "name": "Factures EDF",
        "description": "Créer une tâche pour chaque facture EDF reçue par mail."
    });
    store
        .propose_new_workflow(
            "demo-change-edf".into(),
            "demo-factures-edf".into(),
            definition,
        )
        .await?;
    let card = NewCard {
        id: "demo-card-edf".into(),
        request_id: "demo-request-edf".into(),
        subject: Subject::Change {
            change_id: "demo-change-edf".into(),
        },
        request: json!({
            "demo": true,
            "shown": "Activer le workflow « Factures EDF » : une tâche pour chaque facture EDF reçue par mail ?"
        }),
        options: vec!["Activer".into()],
        urgent: false,
    };
    let rules = cards::CardRules {
        quiet: DEFAULT,
        zone: Arc::new(PARIS),
    };
    let (created_ms, expires_ms) =
        cards::deadline_ms(now, false, &rules.quiet, rules.zone.as_ref())
            .map_err(|reason| EngineError::Store(reason.into()))?;
    match store
        .create_card(card, None, created_ms, expires_ms)
        .await?
    {
        CreateOutcome::Created { .. } => report.cards_created += 1,
        CreateOutcome::DuplicateRequest { .. } => {}
        other => {
            return Err(EngineError::Store(format!(
                "demonstration card refused: {other:?}"
            )));
        }
    }
    let runs = workflows::seed(store, workflows::definitions(), now, before_finish).await?;
    report.workflows_created = runs.workflows_created;
    report.events_admitted = runs.events_admitted;
    report.runs_finished = runs.runs_finished;
    Ok(report)
}
