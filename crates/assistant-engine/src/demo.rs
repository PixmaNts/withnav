//! Demonstration data for a home the owner marked as a demo: a few tasks and one pending card,
//! written through the store's own task and card operations so every rule they enforce applies.
//! Every record says it is a demonstration (`source_label` and data), and seeding twice adds
//! nothing.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use assistant_core::kanban::{Assignee, Creator, TaskKind, TaskState, task::Task};
use assistant_core::time::{quiet::DEFAULT, zone::PARIS};
use serde_json::json;

use crate::cards::{self, CreateOutcome, NewCard, Subject};
use crate::engine::{Engine, EngineError};
use crate::kanban::{CreateResult, CreateTask};

/// The label every demonstration task carries.
pub const DEMO_LABEL: &str = "démo";

/// The persona that coordinates the demonstration's personas.
const COORDINATOR: &str = "coordinator";

/// What one seeding added; zero for both on a second run.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DemoReport {
    pub tasks_created: usize,
    pub cards_created: usize,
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

/// Add the demonstration tasks and card that are not there yet, as of `now`.
pub async fn seed(engine: &Engine, now: SystemTime) -> Result<DemoReport, EngineError> {
    let store = &engine.store;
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
    Ok(report)
}
