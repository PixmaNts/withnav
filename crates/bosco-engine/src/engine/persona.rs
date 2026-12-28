//! What the owner does to a whole persona: pause it, resume it, and retire it before its data is
//! erased. The engine keeps no persona of its own, only the state of an id its tables name; the
//! host decides which ids exist ([`Engine::set_personas`]).
//!
//! A paused persona starts nothing new: no automatic or hand-started task, no delegation, no
//! scheduled task, no event, clock or call of a workflow linked to it, and a run already queued or
//! going waits before its next step. A turn or a step already running is not cut. Work owed
//! to it waits: tasks stay to do, events received meanwhile are held and released on resume,
//! a one-shot scheduled task is put off until the resume, a recurring one skips what it missed.

use bosco_core::definitions::workflow::Workflow;
use std::collections::{BTreeMap, BTreeSet};

use super::{Engine, EngineError};
use crate::store::definitions::{hands, other_reader, other_reader_words};

/// A task or scheduled task that names a persona.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NamedUse {
    pub id: String,
    pub title: String,
}

/// What still depends on a persona, and what retiring it would move.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PersonaUse {
    /// Tasks a turn of the persona holds now.
    pub running_tasks: Vec<NamedUse>,
    /// Approved workflows run as the persona, or whose steps name it as a task's assignee. A
    /// retired one counts until its last admitted run has ended.
    pub workflows: Vec<String>,
    /// Scheduled tasks still scheduled for the persona.
    pub scheduled_tasks: Vec<NamedUse>,
    /// Tasks not finished and not running, which go to the owner when the persona is retired.
    pub open_tasks: u64,
}

impl PersonaUse {
    /// Whether nothing prevents retiring the persona.
    pub fn is_free(&self) -> bool {
        self.running_tasks.is_empty()
            && self.workflows.is_empty()
            && self.scheduled_tasks.is_empty()
    }
}

/// What a resume let go.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PersonaResumed {
    /// Runs of events received during the pause, now queued.
    pub released_runs: usize,
    /// The sources of the runs that may start again, which a host drives.
    pub sources: Vec<String>,
}

/// What [`Engine::retire_persona`] did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PersonaRetired {
    /// Its open tasks are the owner's, its rights revoked, and nothing starts as it any more.
    Done { tasks: u64, grants: u64 },
    /// Something still depends on it; nothing was written.
    InUse(PersonaUse),
}

impl Engine {
    /// The model `persona` answers with now; `None` when the host cannot tell.
    pub fn persona_model(&self, persona: &str) -> Option<bosco_core::app::ModelNow> {
        let agents = self
            .agents
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        agents?.model(persona)
    }

    /// The models that read `persona`'s data in the workflows in service it owns or may call:
    /// each workflow and the model, `decide` steps and other personas' steps.
    pub fn workflow_readers(&self, persona: &str) -> Result<Vec<(String, String)>, EngineError> {
        let (workflows, agents) = (self.workflows_by_id()?, self.agents());
        let model_of = |persona: &str| agents.as_ref()?.model_name(persona);
        let mut found = std::collections::BTreeSet::new();
        for (id, definition) in &workflows {
            let callable = definition
                .callable
                .as_ref()
                .is_some_and(|callable| callable.allow.iter().any(|caller| caller == persona));
            if definition.persona != persona && !callable {
                continue;
            }
            for (_, _, model) in hands(definition.into(), persona, &workflows, &model_of) {
                found.insert((id.clone(), model));
            }
        }
        Ok(found.into_iter().collect())
    }

    /// Why `caller`, restricted to its model, cannot hand its data to the workflow `id`.
    pub fn refused_reader(&self, caller: &str, id: &str) -> Result<Option<String>, EngineError> {
        let Some(agents) = self.agents() else {
            return Ok(None);
        };
        let Some(only) = agents.only_model(caller) else {
            return Ok(None);
        };
        let workflows = self.workflows_by_id()?;
        Ok(workflows.get(id).and_then(|definition| {
            other_reader(definition.into(), caller, &only, &workflows, &|persona| {
                agents.kept_to(persona)
            })
            .map(|(_, model)| other_reader_words(caller, &only, &model))
        }))
    }

    /// Why `from`, restricted to its model, cannot hand its own text to the persona `to`.
    pub fn refused_handover(&self, from: &str, to: &str) -> Option<String> {
        let agents = self.agents()?;
        let only = agents.only_model(from)?;
        if agents.only_model(to).as_deref() == Some(only.as_str()) {
            return None;
        }
        let why = match agents.model_name(to) {
            Some(theirs) if theirs == only => format!(
                "« {to} » peut confier ce qu’il lit à d’autres modèles : activez « N’utiliser \
                 que ce modèle » sur sa page"
            ),
            theirs => format!(
                "« {to} » lit avec {}",
                theirs.as_deref().unwrap_or("un autre modèle")
            ),
        };
        Some(format!(
            "« {from} » n’est lu que par son modèle ({only}) : {why}. Rien ne lui est envoyé ; le \
             propriétaire peut lui confier ce travail lui-même depuis la page."
        ))
    }

    pub(crate) fn workflows_by_id(
        &self,
    ) -> Result<std::collections::BTreeMap<String, Workflow>, EngineError> {
        Ok(self
            .store
            .active_workflows()?
            .iter()
            .filter_map(|found| Workflow::read(found).ok())
            .map(|found| (found.id.clone(), found))
            .collect())
    }

    /// Pauses `id`, whether or not the engine has recorded it yet.
    pub async fn pause_persona(&self, id: &str) -> Result<(), EngineError> {
        self.store.pause_persona(id.into(), self.now_ms()).await?;
        self.notify_board_changed();
        Ok(())
    }

    /// Resumes `id` and queues the runs of the events received while it was paused.
    pub async fn resume_persona(&self, id: &str) -> Result<PersonaResumed, EngineError> {
        let resumed = self.store.resume_persona(id.into()).await?;
        // Every worker that left this persona's work waiting looks again.
        self.notify_board_changed();
        self.scheduled_tasks.notify_one();
        self.clocks.notify_one();
        self.crons.notify_one();
        self.cron_drive.notify_one();
        self.webhook.notify_one();
        self.answers.notify_one();
        self.store.schedule_changed.notify_one();
        Ok(resumed)
    }

    /// The ids of the paused personas.
    pub fn paused_personas(&self) -> Result<BTreeSet<String>, EngineError> {
        Ok(self.store.paused_personas()?)
    }

    /// What depends on `id` now.
    pub fn persona_use(&self, id: &str) -> Result<PersonaUse, EngineError> {
        Ok(self.store.persona_use(id.into())?)
    }

    /// Takes `id` out of the engine before its data is erased, in one transaction: refused while
    /// a task of it runs, an approved workflow or an active scheduled task names it; otherwise its open
    /// tasks become the owner's, its rights on workflows are revoked and it is paused, so nothing
    /// starts as it. `record`, the host's own words for this deletion, is kept in the same
    /// transaction ([`Engine::persona_deletions`]). Finished tasks, runs and attempts keep its id.
    pub async fn retire_persona(
        &self,
        id: &str,
        record: &str,
    ) -> Result<PersonaRetired, EngineError> {
        let retired = self
            .store
            .retire_persona(id.into(), record.into(), self.now_ms())
            .await?;
        self.notify_board_changed();
        Ok(retired)
    }

    /// The record each retired persona was retired with, by id, until it is forgotten.
    pub fn persona_deletions(&self) -> Result<BTreeMap<String, String>, EngineError> {
        Ok(self.store.persona_deletions()?)
    }

    /// Forgets the record and the pause left by [`Engine::retire_persona`], once the persona's data
    /// is erased, so a persona under the same id starts enabled. Changes nothing for one that was
    /// not retired.
    pub async fn forget_retired_persona(&self, id: &str) -> Result<(), EngineError> {
        Ok(self.store.forget_retired_persona(id.into()).await?)
    }
}

#[cfg(test)]
#[path = "persona_tests.rs"]
mod tests;
