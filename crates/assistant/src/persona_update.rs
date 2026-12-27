//! What an update of Bosco brings to a built-in persona whose definition the owner keeps: the
//! tools and the role that are new in the shipped default. His file is never changed without his
//! answer.
//!
//! `<config>/persona-defaults.json` keeps per persona what tells his writing from Bosco's: the
//! shipped tools he ever held or answered for, so that one he took away is not taken for a new
//! one, and the shipped role his file holds, so that one he never edited can be replaced. A home
//! that never recorded them, with a role of its own, cannot tell: the difference with today's
//! default is proposed, said to hold tools he may have removed (`sure: false`), until he answers.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::persona_editor::digest;
use crate::personas::{BUILTIN, Definition, Persona, definition_file, parse_definition, refusal};
use crate::private_file::write_atomically;

const FILE: &str = "persona-defaults.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Seen {
    /// Shipped tools this definition has had or been asked about.
    pub tools: BTreeSet<String>,
    /// Digest of the shipped role his file was last seen holding.
    pub held: Option<String>,
    /// Digest of the last shipped role he answered for.
    pub role: Option<String>,
    /// Whether `tools` is known to be complete.
    pub sure: bool,
}

pub(crate) type Record = BTreeMap<String, Seen>;

/// A tool of today's default the persona does not hold and was never seen with.
#[derive(Debug, Serialize)]
pub(crate) struct Right {
    pub tool: String,
    /// What it lets the persona do, for the owner.
    pub words: &'static str,
}

#[derive(Debug, Serialize)]
pub(crate) struct Role {
    /// He wrote his own: the new one is only shown.
    pub edited: bool,
    pub current: String,
    pub proposed: String,
    /// Names `proposed` in his answer.
    pub digest: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct Update {
    pub persona: String,
    /// The definition's revision his answer must name.
    pub revision: String,
    pub rights: Vec<Right>,
    /// Some of `rights` may be ones he removed himself.
    pub maybe_removed: bool,
    pub role: Option<Role>,
}

/// What a tool lets a persona do, in a few words for the owner. Every tool of a shipped
/// definition has its own (tested).
pub(crate) fn words(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "skill" => "suivre ses guides",
        "ask" => "vous poser une question",
        "request_secret" => "vous demander un secret",
        "read" => "lire des fichiers",
        "grep" => "chercher un texte dans des fichiers",
        "glob" => "trouver des fichiers par leur nom",
        "write" => "écrire des fichiers",
        "edit" => "modifier des fichiers",
        "tasks_read" => "lire les tâches",
        "task_create" => "créer une tâche à votre demande",
        "workflows_read" => "lire les workflows",
        "runs_read" => "lire les exécutions des workflows",
        "questions_read" => "lire les questions et les propositions",
        "workflow_propose" => "proposer un workflow",
        "workflow_test" => "essayer un workflow proposé",
        "workflow_start" => "lancer un workflow à la demande",
        "source_propose" => "proposer une source de données",
        "scheduled_task_propose" => "proposer une tâche programmée",
        "settings_read" => "lire les réglages de Bosco",
        "settings_propose" => "proposer un changement de réglage",
        "mcp_propose" => "proposer un serveur MCP",
        "acp_agent_propose" => "proposer un agent extérieur",
        "personas_list" => "voir vos personas",
        "models_list" => "voir les modèles disponibles",
        "mcp_servers" => "voir les serveurs MCP connectés",
        "persona_propose" => "proposer un persona",
        "extension_sources" => "voir ce qu’une extension peut lire",
        "extension_look" => "consulter une source avant de répondre",
        "extension_read" => "lire une extension",
        "extension_write" => "écrire une extension",
        "extension_try" => "essayer une extension",
        "extension_propose" => "proposer une extension",
        "extension_use" => "ouvrir et utiliser une extension",
        "extension_allow" => "vous demander un accès pour une extension",
        "display" => "dessiner ses réponses",
        "display_keep" => "préparer la conservation d’une réponse",
        "reminder_create" => "poser un rappel",
        "reminder_cancel" => "arrêter un rappel",
        "persona_delegate" => "confier un travail à un autre persona",
        "agent_delegate" => "confier un travail à un agent extérieur",
        "workflow_run_note" => "lancer un workflow sur votre note",
        "workflow_call" => "lancer un workflow",
        _ => return None,
    })
}

/// What one call of `tool` does, in the owner's words; `None` for a tool with no French name.
pub(crate) fn act_words(tool: &str) -> Option<String> {
    let mcp = tool
        .strip_prefix("mcp__")
        .and_then(|rest| rest.split_once("__"));
    let said = match (tool, mcp) {
        (_, Some((server, tool))) => {
            return Some(format!(
                "utiliser l’outil « {tool} » du serveur « {server} »"
            ));
        }
        ("bash", None) => "exécuter une commande",
        ("write", None) => "écrire un fichier",
        ("edit", None) => "modifier un fichier",
        ("fetch", None) => "aller chercher une adresse sur le web",
        _ => words(tool)?,
    };
    Some(said.to_owned())
}

fn shipped(persona: &Persona) -> Option<Definition> {
    let (_, text) = BUILTIN.iter().find(|(of, _)| of == persona)?;
    parse_definition(persona, Path::new("shipped.md"), text).ok()
}

fn role_digest(role: &str) -> String {
    digest(role.trim().as_bytes())
}

/// The tools of `held` that today's default ships.
fn of_default(default: &Definition, held: &[String]) -> impl Iterator<Item = String> {
    held.iter()
        .filter(|tool| default.tools.contains(tool))
        .cloned()
}

/// Brings `record` up to what `persona`'s file, `text`, shows.
fn settle(record: &mut Record, persona: &Persona, text: &str, definition: &Definition) {
    let Some(default) = shipped(persona) else {
        return;
    };
    let shipped_text = BUILTIN.iter().any(|(of, t)| of == persona && *t == text);
    let todays_role = definition.contract == default.contract;
    let new = !record.contains_key(persona.id());
    let seen = record.entry(persona.id().to_owned()).or_default();
    // Bosco's writing: he has had every tool it ships. With nothing recorded yet, today's role is
    // enough to say so.
    if shipped_text || (new && todays_role) {
        seen.tools.extend(default.tools.iter().cloned());
        seen.sure = true;
    }
    if todays_role {
        seen.held = Some(role_digest(&default.contract));
    }
    seen.tools.extend(of_default(&default, &definition.tools));
    // A tool written `false` is his refusal, kept even if he removes the line.
    seen.tools.extend(
        definition
            .agent
            .tools
            .iter()
            .filter(|(_, granted)| !**granted)
            .map(|(tool, _)| tool.clone()),
    );
}

/// The record as kept; empty when there is none. A damaged one is kept aside, and nothing is
/// then known of what any definition had.
pub(crate) fn load(config_dir: &Path) -> std::io::Result<Record> {
    let file = config_dir.join(FILE);
    match std::fs::read(&file) {
        Ok(bytes) => serde_json::from_slice(&bytes).or_else(|error| {
            tracing::warn!(%error, "the record of shipped tools is damaged; kept aside");
            std::fs::rename(&file, config_dir.join(format!("{FILE}.damaged")))?;
            let unknown = BUILTIN
                .iter()
                .map(|(persona, _)| (persona.id().to_owned(), Seen::default()))
                .collect();
            store(config_dir, &unknown)?;
            Ok(unknown)
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Record::new()),
        Err(error) => Err(error),
    }
}

pub(crate) fn store(config_dir: &Path, record: &Record) -> std::io::Result<()> {
    write_atomically(&config_dir.join(FILE), &serde_json::to_vec_pretty(record)?)
}

/// Records what the built-in definitions on disk show, and returns what is new for each. A
/// definition that cannot be read is left out.
pub(crate) fn updates(
    config_dir: &Path,
    personas_dir: &Path,
    personas: &[Persona],
) -> std::io::Result<Vec<Update>> {
    let mut record = load(config_dir)?;
    let before = serde_json::to_vec(&record)?;
    let mut found = Vec::new();
    for persona in personas {
        let Some(default) = shipped(persona) else {
            continue;
        };
        let file = definition_file(personas_dir, persona);
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let Ok(definition) = parse_definition(persona, &file, &text) else {
            continue;
        };
        settle(&mut record, persona, &text, &definition);
        let Some(seen) = record.get(persona.id()) else {
            continue;
        };
        let rights: Vec<Right> = default
            .tools
            .iter()
            .filter(|tool| !definition.tools.contains(tool) && !seen.tools.contains(*tool))
            .filter(|tool| refusal(persona, tool).is_none())
            .filter_map(|tool| {
                Some(Right {
                    tool: tool.clone(),
                    words: words(tool)?,
                })
            })
            .collect();
        let digest = role_digest(&default.contract);
        let his = role_digest(&definition.contract);
        let known = [seen.held.as_ref(), seen.role.as_ref()].contains(&Some(&digest));
        let role = (his != digest && !known).then(|| Role {
            edited: seen.held.as_ref() != Some(&his),
            current: definition.contract.clone(),
            proposed: default.contract.clone(),
            digest,
        });
        if rights.is_empty() && role.is_none() {
            continue;
        }
        found.push(Update {
            persona: persona.id().to_owned(),
            revision: crate::persona_editor::digest(text.as_bytes()),
            maybe_removed: !seen.sure && !rights.is_empty(),
            rights,
            role,
        });
    }
    if serde_json::to_vec(&record)? != before {
        store(config_dir, &record)?;
    }
    Ok(found)
}

/// Keeps what a saved definition held, before and after: a tool he removes by that save is
/// then known to be one he had.
pub(crate) fn saved(config_dir: &Path, persona: &Persona, held: [&Definition; 2]) {
    let result = load(config_dir).and_then(|mut record| {
        let (Some(default), Some(seen)) = (shipped(persona), record.get_mut(persona.id())) else {
            return Ok(());
        };
        for definition in held {
            seen.tools.extend(of_default(&default, &definition.tools));
        }
        store(config_dir, &record)
    });
    if let Err(error) = result {
        tracing::warn!(persona = persona.id(), %error, "the shipped tools seen are not recorded");
    }
}

/// Whether `tools` are all shipped to `persona` today: what an answer may name.
pub(crate) fn ships(persona: &Persona, tools: &[String]) -> bool {
    shipped(persona).is_some_and(|d| tools.iter().all(|tool| d.tools.contains(tool)))
}

/// Records his answer about `tools`, and about the role when `role`.
pub(crate) fn answered(
    config_dir: &Path,
    persona: &Persona,
    tools: &[String],
    role: Option<&str>,
) -> std::io::Result<()> {
    let mut record = load(config_dir)?;
    let seen = record.entry(persona.id().to_owned()).or_default();
    seen.tools.extend(tools.iter().cloned());
    if let Some(role) = role {
        seen.role = Some(role.to_owned());
    }
    if !tools.is_empty() {
        seen.sure = true;
    }
    store(config_dir, &record)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given every shipped definition
    // When a tool of it is proposed to the owner
    // Then it has words of what it lets do
    #[test]
    fn every_shipped_tool_has_words() {
        for (persona, _) in BUILTIN {
            for tool in shipped(&persona).unwrap().tools {
                assert!(words(&tool).is_some(), "{tool}");
            }
        }
    }

    // Given a record holding a tool a former default shipped
    // When his file is today's default again
    // Then what was seen is added to, never replaced
    #[test]
    fn what_was_seen_is_never_forgotten() {
        let (persona, text) = BUILTIN[0].clone();
        let definition = shipped(&persona).unwrap();
        let mut record = Record::new();
        record
            .entry(persona.id().to_owned())
            .or_default()
            .tools
            .insert("retired".into());
        settle(&mut record, &persona, text, &definition);
        assert!(record[persona.id()].tools.contains("retired"));
    }
}
