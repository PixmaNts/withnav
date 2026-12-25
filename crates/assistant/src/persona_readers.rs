//! Who reads what a persona reads, with today's settings, in the owner's words: one line per
//! model, what it is given and when, and what does not run when the persona keeps to its own.

use std::sync::Arc;

use serde::Serialize;
use withnav_harness::assignments::Layer;
use withnav_harness::provider::config::ModelsConfig;
use withnav_harness::settings::ReviewMode;

use crate::persona_editor::PersonaEditor;
use crate::persona_host::HostCore;
use crate::personas::{Definition, Persona};

const CONVERSATION: &str = "La conversation, à chaque message : vos messages, ses réponses, les \
résultats de ses outils, sa mémoire, et les pas « agent » de ses workflows.";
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
const LEARNING: &str = "L’apprentissage, quand une conversation est finie : vos messages, les \
réponses, et ce qui est déjà retenu de vous.";
const COORDINATOR: &str = "Ce que le Coordinateur lit de lui quand vous le lui demandez : ses \
tâches, leurs résultats, et la réponse d’un travail délégué.";
const STILL_READ: &str = "Le Coordinateur, avec son propre modèle, peut encore lire les tâches \
que ce persona écrit et ses réponses à une délégation.";
const CHANGED: &str = "Si vous choisissez un autre modèle dans une conversation, c’est lui qui \
la lit.";

#[derive(Debug, Serialize)]
pub struct Readers {
    pub lines: Vec<Reader>,
    /// What does not run because the persona keeps to its own model.
    pub not_run: Vec<String>,
    pub note: &'static str,
    /// What the Coordinator may still read of a persona restricted to its model.
    pub coordinator_note: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct Reader {
    pub model: String,
    pub provider: Option<String>,
    pub jobs: Vec<String>,
}

pub(crate) fn readers(core: &Arc<HostCore>, persona: &Persona, definition: &Definition) -> Readers {
    let config = &core.dirs.config_dir;
    let settings = withnav_harness::settings::load(config).unwrap_or_default();
    let models = ModelsConfig::load(&core.dirs.models_path()).ok();
    let editor = PersonaEditor::new(Arc::clone(core));
    let own = editor.model_view(persona, definition).effective;
    let layer = |layer| {
        let models = models.as_ref()?;
        withnav_harness::provider::layers::assigned(models, config, layer)
            .ok()
            .map(|assigned| assigned.name.to_string())
    };
    let instinct = layer(Layer::Instinct);
    let meta = layer(Layer::Metacognition);
    let only = definition.only_model;

    let mut lines: Vec<Reader> = Vec::new();
    let mut not_run = Vec::new();
    let mut read = |model: &Option<String>, job: String| {
        let Some(model) = model else {
            return;
        };
        match lines.iter_mut().find(|line| &line.model == model) {
            Some(line) => line.jobs.push(job),
            None => lines.push(Reader {
                model: model.clone(),
                provider: models
                    .as_ref()
                    .and_then(|models| models.resolve(model).ok())
                    .map(|resolved| resolved.provider_name),
                jobs: vec![job],
            }),
        }
    };
    read(&own, CONVERSATION.to_owned());
    let writer = settings
        .compaction_writer()
        .is_ok_and(|writer| writer == "metacognition")
        .then(|| meta.clone())
        .flatten()
        .filter(|_| !only);
    read(&writer.or_else(|| own.clone()), SUMMARY.to_owned());
    let reviews = !matches!(settings.permissions_review(), Ok(ReviewMode::Off) | Err(_));
    // The review reads what the permission judgement left to the owner: none without it.
    if reviews && meta.is_some() && instinct.is_some() && !only {
        read(&meta, REVIEW.to_owned());
    }
    if only {
        read(&own, GOAL.to_owned());
    } else if meta.is_some() {
        read(&meta, GOAL.to_owned());
    }
    let watched = instinct.is_some() && settings.agent_watchdog_interval_secs() != Ok(0);
    if only {
        if instinct.is_some() {
            not_run.push(
                "Le jugement des permissions : un appel sans règle écrite vous est demandé."
                    .to_owned(),
            );
            if reviews && meta.is_some() {
                not_run.push(
                    "La relecture d’une demande de permission : la carte attend votre seule \
                     réponse."
                        .to_owned(),
                );
            }
            not_run.push(
                "Le tri avant un résumé : le résumé reçoit les résultats d’outils tels quels."
                    .to_owned(),
            );
        }
        if watched {
            not_run.push(
                "La surveillance des longs travaux : un tour est arrêté après un nombre de pas \
                 fixe, et vous décidez de le reprendre."
                    .to_owned(),
            );
        }
    } else {
        read(&instinct, PRUNING.to_owned());
        read(&instinct, PERMISSIONS.to_owned());
        if watched {
            read(&instinct, WATCH.to_owned());
            read(&meta, WATCH.to_owned());
        }
    }
    if crate::settings::read_memory(config).is_ok_and(|(memory, _)| memory.learn) {
        let learning = settings
            .get_dotted(&format!(
                "layers.{}",
                assistant_core::admin::assignments::LEARNING
            ))
            .filter(|_| !only)
            .and_then(|value| {
                crate::learning::model::assigned(models.as_ref()?, value)
                    .ok()
                    .map(|assigned| assigned.name.to_string())
            });
        read(&learning.or_else(|| own.clone()), LEARNING.to_owned());
    }
    // What is listed is what would be done: the same checks as the calls themselves.
    let mut refused = std::collections::BTreeSet::new();
    for (workflow, model) in core
        .engine
        .workflow_readers(persona.id())
        .unwrap_or_default()
    {
        match core.engine.refused_reader(persona.id(), &workflow) {
            Ok(Some(why)) => {
                if refused.insert(workflow.clone()) {
                    not_run.push(format!("Le workflow « {workflow} » : {why}"));
                }
            }
            _ => read(
                &Some(model),
                format!("Le workflow « {workflow} » : les données qu’il lui confie."),
            ),
        }
    }
    let live = core.live.current();
    let model_of = |persona: &Persona| {
        editor
            .model_view(persona, live.definition(persona)?)
            .effective
    };
    let delegates = definition.tools.iter().any(|t| t == "persona_delegate");
    if delegates {
        for other in live.personas().filter(|other| *other != persona) {
            if let Some(why) = core.engine.refused_handover(persona.id(), other.id()) {
                not_run.push(why);
                continue;
            }
            read(
                &model_of(other),
                format!(
                    "Un travail que vous lui faites confier à « {} » : le but qu’il lui écrit.",
                    other.id()
                ),
            );
        }
    }
    if !definition.agents.is_empty() {
        let declared = crate::acp_agents::Agents::read(config)
            .map(|(_, declared)| declared.agents)
            .unwrap_or_default();
        for agent in declared
            .iter()
            .filter(|agent| agent.enabled && definition.agents.contains(&agent.id))
        {
            if only {
                not_run.push(format!(
                    "Le travail confié à l’agent « {} » : rien ne lui est confié, il appelle son \
                     propre modèle.",
                    agent.name
                ));
                continue;
            }
            read(
                &Some(format!("Agent « {} », son propre modèle", agent.name)),
                "Un travail que vous lui faites confier : le but et vos mots de ce message."
                    .to_owned(),
            );
        }
    }
    if !persona.is_coordinator()
        && live.definition(&Persona::Coordinator).is_some_and(|d| {
            d.tools
                .iter()
                .any(|t| t == "tasks_read" || t == "persona_delegate")
        })
    {
        let coordinator = model_of(&Persona::Coordinator);
        if coordinator != own {
            read(&coordinator, COORDINATOR.to_owned());
        }
    }
    Readers {
        lines,
        not_run,
        note: CHANGED,
        coordinator_note: (only && !persona.is_coordinator()).then_some(STILL_READ),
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
