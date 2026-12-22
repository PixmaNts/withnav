//! What the owner does to a whole persona: pause it, resume it, and retire it before its data is
//! erased. The engine keeps no persona of its own, only the state of an id its tables name; the
//! host decides which ids exist ([`Engine::set_personas`]).
//!
//! A paused persona starts nothing new: no automatic or hand-started task, no delegation, no
//! mission, no event, clock or call of a workflow linked to it, and a run already queued or
//! going waits before its next step. A turn or a step already running is not cut. Work owed
//! to it waits: tasks stay to do, events received meanwhile are held and released on resume,
//! a one-shot mission is put off until the resume, a recurring one skips what it missed.

use std::collections::{BTreeMap, BTreeSet};

use super::{Engine, EngineError};

/// A task or mission that names a persona.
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
    /// Missions still scheduled for the persona.
    pub missions: Vec<NamedUse>,
    /// Tasks not finished and not running, which go to the owner when the persona is retired.
    pub open_tasks: u64,
}

impl PersonaUse {
    /// Whether nothing prevents retiring the persona.
    pub fn is_free(&self) -> bool {
        self.running_tasks.is_empty() && self.workflows.is_empty() && self.missions.is_empty()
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
        self.missions.notify_one();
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
    /// a task of it runs, an approved workflow or an active mission names it; otherwise its open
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
    /// is erased or its deletion dropped, so a persona under the same id starts enabled. Changes
    /// nothing for one that was not retired.
    pub async fn forget_retired_persona(&self, id: &str) -> Result<(), EngineError> {
        Ok(self.store.forget_retired_persona(id.into()).await?)
    }
}

#[cfg(test)]
#[path = "persona_tests.rs"]
mod tests;
