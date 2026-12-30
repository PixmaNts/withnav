//! A scheduled task, as `scheduled_task_propose` prepares it: the owner's own request, checked as
//! his is, which he may correct before he accepts. Delays count from his acceptance.

use std::sync::Arc;

use bosco_core::api::web::NewScheduledTask;
use bosco_core::display::words;
use bosco_engine::EngineError;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Change as Accepted, Content, Line, Prepared, Refused, Sheet};
use crate::persona_host::HostCore;

#[derive(Serialize, Deserialize)]
pub(crate) struct Change(NewScheduledTask);

pub(crate) fn schema() -> Value {
    json!({
        "description": "Propose a scheduled task for the owner to accept: one turn of a persona on a goal, once (in_minutes from his acceptance, or at an RFC 3339 instant) or repeated every_minutes. It is checked as one he writes himself, and he may correct it before he accepts. Nothing is scheduled until then: never claim it is. To correct one still waiting, give its id in replaces and every field again.",
        "parameters": {
            "type": "object",
            "properties": {
                "persona": {"type": "string", "description": "The id of the persona that will run it (see personas_list)."},
                "goal": {"type": "string", "description": "What the persona must do at each firing, self-contained: it sees nothing of this conversation."},
                "title": {"type": "string", "description": "A short title; the goal's first line when absent."},
                "in_minutes": {"type": "integer", "minimum": 1, "description": "Once, this many minutes after he accepts."},
                "at": {"type": "string", "description": "Once, at this RFC 3339 instant (with its offset), within a year."},
                "every_minutes": {"type": "integer", "minimum": 1, "description": "Repeat every this many minutes; alone, the first firing is one interval after he accepts."},
                "replaces": {"type": "string", "description": "the id of the waiting proposal this one corrects"}
            },
            "required": ["persona", "goal"],
            "additionalProperties": false
        }
    })
}

/// Why the engine would not schedule it, in its words.
fn why(error: EngineError) -> String {
    match error {
        EngineError::Invalid(errors) => errors
            .iter()
            .map(|d| format!("{}: {}", d.path, d.message))
            .collect::<Vec<_>>()
            .join(" ; "),
        other => other.to_string(),
    }
}

pub(crate) fn prepare(host: &Arc<HostCore>, mut args: Value) -> Result<Prepared, Refused> {
    let replaces = args
        .as_object_mut()
        .and_then(|args| args.remove("replaces"))
        .and_then(|id| id.as_str().map(str::to_owned));
    let mut scheduled_task: NewScheduledTask =
        serde_json::from_value(args).map_err(|e| ("invalid_arguments", e.to_string()))?;
    let checked = host
        .engine
        .check_scheduled_task(&scheduled_task)
        .map_err(|error| {
            let code = match error {
                EngineError::Invalid(_) => "invalid_scheduled_task",
                _ => "unavailable",
            };
            (code, why(error))
        })?;
    scheduled_task.persona = checked.persona;
    scheduled_task.goal = checked.goal;
    scheduled_task.title = Some(checked.title.clone());
    let name = host.live.current().shown_name(&scheduled_task.persona);
    let sheet = Sheet {
        lines: vec![
            Line::new("Persona", name.clone()),
            Line::new("Titre", checked.title.clone()),
            Line::new("But", scheduled_task.goal.clone()),
            Line::new("Quand", when(&scheduled_task, host)),
        ],
        warnings: vec![format!(
            "À chaque échéance, un vrai tour de {name} tourne en arrière-plan, avec ses droits, shell et fetch compris : il peut consommer des jetons, ce que le but demande peut partir sans autre question, et ce qui demanderait votre accord lui est refusé."
        )],
        link: Some("#taches".to_owned()),
        edit: Some(json!(scheduled_task)),
        ..Sheet::accepted_by("Programmer")
    };
    Ok(Prepared {
        kind: "scheduled_task",
        target: None,
        summary: format!("Tâche programmée « {} »", checked.title),
        replaces,
        content: Content {
            sheet,
            change: Accepted::ScheduledTask(Change(scheduled_task)),
        },
    })
}

/// When it runs, in words that stay true while the proposal waits.
fn when(scheduled_task: &NewScheduledTask, host: &HostCore) -> String {
    let after = |minutes| format!("{} après votre accord", duration(minutes));
    let first = match (&scheduled_task.at, scheduled_task.in_minutes) {
        (Some(at), _) => Some(format!("le {}", words(at, host.engine.owner_zone().1))),
        (None, minutes) => minutes.map(after),
    };
    match scheduled_task.every_minutes {
        None => format!("Une fois, {}", first.unwrap_or_default()),
        Some(every) => {
            let period = match every {
                60 => "Toutes les heures".to_owned(),
                1440 => "Tous les jours".to_owned(),
                m if m % 1440 == 0 => format!("Tous les {} jours", m / 1440),
                m => format!("Toutes les {}", duration(m)),
            };
            let first = first.unwrap_or_else(|| after(every));
            format!("{period}, jusqu’à ce que vous l’arrêtiez ; premier tour {first}")
        }
    }
}

/// « 15 min », « 4 h », « 1 h 30 », « 2 j ».
fn duration(minutes: u64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        _ if minutes % 1440 == 0 => format!("{} j", minutes / 1440),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m:02}"),
    }
}

impl Change {
    pub(super) fn blocked(&self, host: &HostCore) -> Option<String> {
        host.engine.check_scheduled_task(&self.0).err().map(why)
    }

    pub(super) async fn apply(
        self,
        host: &HostCore,
        id: &str,
        edited: Option<Value>,
    ) -> Result<(), String> {
        let scheduled_task = match edited {
            Some(edited) => serde_json::from_value(edited).map_err(|e| e.to_string())?,
            None => self.0,
        };
        let scheduled = host.engine.accept_scheduled_task(scheduled_task, id).await;
        scheduled.map(drop).map_err(why)
    }
}
