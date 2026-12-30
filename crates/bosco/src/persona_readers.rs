//! Who reads what a persona reads, with today's settings, in the owner's words: one line per
//! model, what it is given and when, and what does not run when the persona keeps to its own.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use withnav_harness::assignments::Layer;
use withnav_harness::provider::config::ModelsConfig;
use withnav_harness::settings::ReviewMode;

use crate::persona_host::HostCore;
use crate::personas::{Definition, Persona};

const CONVERSATION: &str = "La conversation, à chaque message : vos messages, ses réponses, les \
résultats de ses outils, et les pas « agent » de ses workflows.";
const SUMMARY: &str = "Le résumé, quand une conversation devient trop longue : toute la partie \
résumée.";
const PRUNING: &str =
    "Le tri avant un résumé : les anciens résultats d’outils, pour dire lesquels comptent encore.";
const PERMISSIONS: &str = "Le jugement des permissions, quand aucune règle écrite ne tranche : \
vos derniers messages et l’action demandée.";
const REVIEW: &str = "La relecture d’une demande de permission, pendant qu’elle vous attend : \
la demande et vos derniers messages.";
const GOAL: &str = "La vérification de l’objectif, à la fin d’un tour d’une conversation qui en \
a un : ce qui a été fait et les derniers mots de la réponse.";
const WATCH: &str = "La surveillance d’un long travail, de temps en temps : le but et les derniers appels d’outils.";
const BOSCO: &str = "Ce que Bosco lit de lui quand vous le lui demandez : ses \
tâches, leurs résultats, et la réponse d’un travail délégué.";
const STILL_READ: &str = "Bosco, avec son propre modèle, peut encore lire les tâches \
que ce persona écrit et ses réponses à une délégation.";
const NO_PERMISSIONS: &str =
    "Le jugement des permissions : un appel sans règle écrite vous est demandé.";
const NO_REVIEW: &str = "La relecture d’une demande de permission : la demande attend votre seule \
réponse.";
const NO_PRUNING: &str =
    "Le tri avant un résumé : le résumé reçoit les résultats d’outils tels quels.";
const NO_WATCH: &str = "La surveillance des longs travaux : un tour est arrêté après un nombre de \
pas fixe, et vous décidez de le reprendre.";
const CHANGED: &str = "Si vous choisissez un autre modèle dans une conversation, c’est lui qui \
la lit.";

#[derive(Debug, Serialize)]
pub struct Readers {
    pub lines: Vec<Reader>,
    /// What does not run because the persona keeps to its own model.
    pub not_run: Vec<String>,
    pub note: &'static str,
    /// What Bosco may still read of a persona restricted to its model.
    pub bosco_note: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct Reader {
    pub model: String,
    pub provider: Option<String>,
    pub jobs: Vec<String>,
}

pub(crate) fn readers(core: &Arc<HostCore>, persona: &Persona, definition: &Definition) -> Readers {
    let live = core.live.current();
    let model_of = |persona: &Persona| {
        core.model_view(persona, live.definition(persona)?)
            .effective
    };
    let own = core.model_view(persona, definition).effective;
    let only = definition.header.only_model;

    let mut found = Found {
        models: ModelsConfig::load(&core.dirs.models_path()).ok(),
        lines: Vec::new(),
        not_run: Vec::new(),
    };
    found.conversation(&core.dirs.config_dir, &own, only);
    found.workflows(core, persona);
    if definition.tools.iter().any(|t| t == "persona_delegate") {
        for other in live.personas().filter(|other| *other != persona) {
            match core.engine.refused_handover(persona.id(), other.id()) {
                Some(why) => found.not_run.push(why),
                None => found.read(
                    &model_of(other),
                    format!(
                        "Un travail que vous lui faites confier à « {} » : le but qu’il lui écrit.",
                        other.id()
                    ),
                ),
            }
        }
    }
    found.outside_agents(&core.dirs.config_dir, &definition.header.agents, only);
    let bosco_reads = live.definition(&Persona::Bosco).is_some_and(|d| {
        d.tools
            .iter()
            .any(|t| t == "tasks_read" || t == "persona_delegate")
    });
    if !persona.is_bosco() && bosco_reads {
        let bosco = model_of(&Persona::Bosco);
        if bosco != own {
            found.read(&bosco, BOSCO);
        }
    }
    Readers {
        lines: found.lines,
        not_run: found.not_run,
        note: CHANGED,
        bosco_note: (only && !persona.is_bosco()).then_some(STILL_READ),
    }
}

/// What is found so far. What is listed is what would be done: the same checks as the calls
/// themselves.
struct Found {
    models: Option<ModelsConfig>,
    lines: Vec<Reader>,
    not_run: Vec<String>,
}

impl Found {
    /// Adds `job` to what `model` reads; a role without a model reads nothing.
    fn read(&mut self, model: &Option<String>, job: impl Into<String>) {
        let Some(model) = model else {
            return;
        };
        let job = job.into();
        match self.lines.iter_mut().find(|line| &line.model == model) {
            Some(line) => line.jobs.push(job),
            None => self.lines.push(Reader {
                model: model.clone(),
                provider: self
                    .models
                    .as_ref()
                    .and_then(|models| models.resolve(model).ok())
                    .map(|resolved| resolved.provider_name),
                jobs: vec![job],
            }),
        }
    }

    /// The model the owner gave the role `layer`.
    fn role(&self, config: &Path, layer: Layer) -> Option<String> {
        withnav_harness::provider::layers::assigned(self.models.as_ref()?, config, layer)
            .ok()
            .map(|assigned| assigned.name.to_string())
    }

    /// The persona's own conversations, and the roles that watch over them.
    fn conversation(&mut self, config: &Path, own: &Option<String>, only: bool) {
        let settings = withnav_harness::settings::load(config).unwrap_or_default();
        let instinct = self.role(config, Layer::Instinct);
        let meta = self.role(config, Layer::Metacognition);
        // The review reads what the permission judgement left to the owner: none without it.
        let reviewed = !matches!(settings.permissions_review(), Ok(ReviewMode::Off) | Err(_))
            && meta.is_some()
            && instinct.is_some();
        let watched = instinct.is_some() && settings.agent_watchdog_interval_secs() != Ok(0);

        self.read(own, CONVERSATION);
        if only {
            self.read(own, SUMMARY);
            self.read(own, GOAL);
            for (would_run, without) in [
                (instinct.is_some(), NO_PERMISSIONS),
                (reviewed, NO_REVIEW),
                (instinct.is_some(), NO_PRUNING),
                (watched, NO_WATCH),
            ] {
                if would_run {
                    self.not_run.push(without.to_owned());
                }
            }
            return;
        }
        let meta_writes = settings
            .compaction_writer()
            .is_ok_and(|writer| writer == "metacognition");
        let writer = if meta_writes && meta.is_some() {
            &meta
        } else {
            own
        };
        self.read(writer, SUMMARY);
        if reviewed {
            self.read(&meta, REVIEW);
        }
        self.read(&meta, GOAL);
        self.read(&instinct, PRUNING);
        self.read(&instinct, PERMISSIONS);
        if watched {
            self.read(&instinct, WATCH);
            self.read(&meta, WATCH);
        }
    }

    fn workflows(&mut self, core: &HostCore, persona: &Persona) {
        let mut refused = BTreeSet::new();
        for (workflow, model) in core
            .engine
            .workflow_readers(persona.id())
            .unwrap_or_default()
        {
            match core.engine.refused_reader(persona.id(), &workflow) {
                Ok(Some(why)) => {
                    if refused.insert(workflow.clone()) {
                        self.not_run
                            .push(format!("Le workflow « {workflow} » : {why}"));
                    }
                }
                _ => self.read(
                    &Some(model),
                    format!("Le workflow « {workflow} » : les données qu’il lui confie."),
                ),
            }
        }
    }

    fn outside_agents(&mut self, config: &Path, entrusted: &[String], only: bool) {
        if entrusted.is_empty() {
            return;
        }
        let declared = crate::acp_agents::Agents::read(config)
            .map(|(_, declared)| declared.agents)
            .unwrap_or_default();
        for agent in declared
            .iter()
            .filter(|agent| agent.enabled && entrusted.contains(&agent.id))
        {
            if only {
                self.not_run.push(format!(
                    "Le travail confié à l’agent « {} » : rien ne lui est confié, il appelle son \
                     propre modèle.",
                    agent.name
                ));
            } else {
                self.read(
                    &Some(format!("Agent « {} », son propre modèle", agent.name)),
                    "Un travail que vous lui faites confier : le but et vos mots de ce message.",
                );
            }
        }
    }
}

/// Whether the host has a model for the « Décision » role.
pub(crate) fn decision_model(core: &HostCore) -> bool {
    let config = &core.dirs.config_dir;
    ModelsConfig::load(&core.dirs.models_path())
        .ok()
        .is_some_and(|models| {
            withnav_harness::provider::layers::assigned(&models, config, Layer::Instinct).is_ok()
        })
}
