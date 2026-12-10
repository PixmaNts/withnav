//! The coordinator's capability section: what the persona is told it can use, built when each
//! session starts or resumes from the tools that session's registry really holds, never from a
//! static claim.
//!
//! A static line in the role prompt ("the assistant's own capabilities are not wired yet") made
//! the coordinator tell its owner that its tools and mail were disconnected while every one of
//! them was registered (observed 2026-12 on the owner's session). The section is therefore
//! derived from the registry the harness hands to [`SessionHooks::configure_session_actor`]:
//! WithNav's tools and the tools of every MCP server that was ready at that moment, filtered by
//! the coordinator's ceiling exactly as the harness filters them right after the hook.
//!
//! What was declared at start ([`Declared`]) but holds no tool in that registry is listed as
//! unavailable with a fixed reason: not configured (and which configuration), or its server was
//! not ready when the conversation opened. A server's own error text, stderr, URL, command or
//! environment is never copied: they can hold private paths or credentials.
//!
//! MCP servers become ready asynchronously and the harness adds their tools between two turns;
//! the section stays a snapshot of the session's start, so it tells the model that its tool
//! list has the last word.

use std::collections::BTreeSet;
use std::sync::Arc;

use withnav::agent::actor::AgentActor;
use withnav::agent::host::HostComposition;
use withnav::session::{SessionHooks, StartedSession};

/// The heading the section opens with.
pub const HEADING: &str = "Capacités de cette conversation";

/// Why a capability the coordinator knows of was not declared when it started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Undeclared {
    /// The coordinator was started without the prototype's bridge.
    NoBridge,
    /// No prototype mail configuration was given (`ASSISTANT_POC_MAIL_CONFIG` unset).
    MailConfigUnset,
    /// The prototype mail configuration could not be read or is invalid; the detail stays in
    /// the coordinator's log.
    MailConfigInvalid,
    /// N1 was not declared.
    NoN1,
}

impl Undeclared {
    fn reason(&self) -> &'static str {
        match self {
            Self::NoBridge => "le coordinateur a été démarré sans le pont du prototype",
            Self::MailConfigUnset => {
                "aucune configuration mail du prototype n'a été donnée au coordinateur \
                 (ASSISTANT_POC_MAIL_CONFIG non défini)"
            }
            Self::MailConfigInvalid => {
                "la configuration mail du prototype est illisible ou invalide \
                 (le détail est dans le journal du coordinateur)"
            }
            Self::NoN1 => "N1 n'a pas été déclaré au démarrage du coordinateur",
        }
    }
}

/// One source of tools: WithNav's own registry, or one MCP server.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Source {
    /// The MCP server id; `None` for WithNav's own tools.
    server: Option<String>,
    label: String,
    /// The tool names (wire names) this source should bring; empty when any tool of the
    /// server counts (an owner server offers what it offers).
    expected: Vec<String>,
    /// Set when the source was not declared at all.
    undeclared: Option<Undeclared>,
}

impl Source {
    fn owns(&self, name: &str) -> bool {
        match &self.server {
            None => !name.starts_with("mcp__"),
            Some(server) => name
                .strip_prefix("mcp__")
                .and_then(|rest| rest.split_once("__"))
                .is_some_and(|(id, tool)| id == server && !tool.is_empty()),
        }
    }
}

/// Every source the coordinator declared, or knows of and did not declare, at start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Declared {
    sources: Vec<Source>,
}

/// One MCP server's wire names.
fn wire(server: &str, tools: &[&str]) -> Vec<String> {
    tools
        .iter()
        .map(|tool| format!("mcp__{server}__{tool}"))
        .collect()
}

impl Declared {
    /// WithNav's registry tools of the coordinator's ceiling ([`crate::TOOLS`]).
    pub fn registry() -> Self {
        Self {
            sources: vec![Source {
                server: None,
                label: "Outils WithNav (fichiers du dossier de l'assistant, commandes, pages web, \
                        compétences)"
                    .into(),
                // The harness installs `skill` only when the workspace holds skills: its
                // absence is no missing capability, so it is listed only when present.
                expected: crate::TOOLS
                    .iter()
                    .filter(|t| **t != "skill")
                    .map(|t| (*t).to_owned())
                    .collect(),
                undeclared: None,
            }],
        }
    }

    fn push(&mut self, server: &str, label: &str, expected: Vec<String>, why: Option<Undeclared>) {
        self.sources.push(Source {
            server: Some(server.to_owned()),
            label: label.to_owned(),
            expected,
            undeclared: why,
        });
    }

    /// The prototype's bridge: declared, or why not.
    pub fn bridge(mut self, why_not: Option<Undeclared>) -> Self {
        self.push(
            crate::bridge::SERVER,
            "Assistant du prototype (état, mails lus, tâches, workflows)",
            wire(crate::bridge::SERVER, &crate::bridge::TOOLS),
            why_not,
        );
        self
    }

    /// The owner's Thunderbird server, read-only tools: declared, or why not.
    pub fn thunderbird(mut self, why_not: Option<Undeclared>) -> Self {
        self.push(
            crate::bridge::THUNDERBIRD,
            "Thunderbird (lecture seule de la boîte mail)",
            wire(
                crate::bridge::THUNDERBIRD,
                &crate::bridge::THUNDERBIRD_TOOLS,
            ),
            why_not,
        );
        self
    }

    /// N1, the sandboxed data transform: declared, or why not.
    pub fn n1(mut self, why_not: Option<Undeclared>) -> Self {
        self.push(
            crate::n1::SERVER,
            "N1 (calcul sur des données, dans un bac à sable)",
            wire(crate::n1::SERVER, &[crate::n1::TOOL]),
            why_not,
        );
        self
    }

    /// The owner's own MCP servers, by id; only the id is ever shown.
    pub fn owner_servers<'a>(mut self, ids: impl IntoIterator<Item = &'a String>) -> Self {
        for id in ids {
            self.push(
                id,
                &format!("Serveur MCP du propriétaire « {id} »"),
                Vec::new(),
                None,
            );
        }
        self
    }

    /// The section for a session whose registry holds `registered` (tool names already within
    /// the coordinator's ceiling). Tools no declared source owns are listed too, so the
    /// section never offers less than the model's tool list.
    pub fn section(&self, registered: &BTreeSet<String>) -> String {
        let mut available = Vec::new();
        let mut missing = Vec::new();
        let mut claimed = BTreeSet::new();
        for source in &self.sources {
            let held: Vec<&String> = registered.iter().filter(|n| source.owns(n)).collect();
            claimed.extend(held.iter().map(|n| (*n).clone()));
            if let Some(why) = &source.undeclared {
                missing.push(format!("- {} : {}.", source.label, why.reason()));
                continue;
            }
            if held.is_empty() {
                let why = match source.server {
                    Some(_) => {
                        "son serveur n'était pas prêt à l'ouverture de cette conversation \
                         (démarrage en cours ou connexion en échec)"
                    }
                    None => "aucun de ces outils n'est installé dans cette conversation",
                };
                missing.push(format!("- {} : {why}.", source.label));
                continue;
            }
            available.push(format!("- {} : {}.", source.label, quoted(&held)));
            let absent: Vec<&String> = source
                .expected
                .iter()
                .filter(|t| !registered.contains(*t))
                .collect();
            if !absent.is_empty() {
                let names: Vec<String> = absent.iter().map(|t| format!("« {t} »")).collect();
                missing.push(format!(
                    "- {} : {} absent(s) de cette conversation, non proposé(s) par sa source.",
                    source.label,
                    names.join(", ")
                ));
            }
        }
        let other: Vec<&String> = registered.difference(&claimed).collect();
        if !other.is_empty() {
            available.push(format!("- Autres outils : {}.", quoted(&other)));
        }
        let mut text = format!(
            "{HEADING} (relevées dans la liste réelle de tes outils à l'ouverture de la \
             conversation, jamais supposées) :\n"
        );
        if available.is_empty() {
            text.push_str("Disponibles : aucun outil.\n");
        } else {
            text.push_str("Disponibles :\n");
            text.push_str(&available.join("\n"));
            text.push('\n');
        }
        if !missing.is_empty() {
            text.push_str("Indisponibles :\n");
            text.push_str(&missing.join("\n"));
            text.push('\n');
        }
        text.push_str(
            "Règles :\n\
             - Un outil présent dans ta liste d'outils est utilisable : ne prétends jamais le \
             contraire. Ta liste d'outils a le dernier mot sur ce relevé ; un outil qui y \
             apparaît plus tard est utilisable lui aussi.\n\
             - Si le propriétaire demande une capacité indisponible, nomme-la et donne la \
             raison indiquée ici, sans en inventer d'autre.\n\
             - Chaque appel d'outil reste soumis aux autorisations du propriétaire.",
        );
        text
    }
}

fn quoted(names: &[&String]) -> String {
    names
        .iter()
        .map(|n| format!("`{n}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Sets each coordinator session's capability section from its registry, as the session
/// starts or resumes. Changes nothing else of the actor.
#[derive(Debug, Clone)]
pub struct CapabilityHooks {
    host: Arc<HostComposition>,
    declared: Declared,
}

impl CapabilityHooks {
    /// `host` is the composition the service runs (its ceiling filters the registry the same
    /// way the harness does after this hook).
    pub fn new(host: Arc<HostComposition>, declared: Declared) -> Self {
        Self { host, declared }
    }
}

impl SessionHooks for CapabilityHooks {
    fn configure_actor(&self, _editor: bool, _actor: &mut AgentActor) {}

    fn configure_session_actor(&self, _cx: &StartedSession, actor: &mut AgentActor) {
        let registered: BTreeSet<String> = actor
            .registry
            .names()
            .into_iter()
            .filter(|name| self.host.permits(name))
            .collect();
        actor.system_prompt = Some(self.declared.section(&registered));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: impl IntoIterator<Item = String>) -> BTreeSet<String> {
        list.into_iter().collect()
    }

    fn all_declared() -> Declared {
        Declared::registry()
            .bridge(None)
            .thunderbird(None)
            .n1(None)
            .owner_servers(&["files".to_owned()])
    }

    fn everything() -> BTreeSet<String> {
        let mut all: BTreeSet<String> = crate::TOOLS.iter().map(|t| (*t).to_owned()).collect();
        all.extend(crate::bridge::wire_names());
        all.extend(crate::bridge::thunderbird_wire_names());
        all.insert(format!("mcp__{}__{}", crate::n1::SERVER, crate::n1::TOOL));
        all.insert("mcp__files__echo".into());
        all
    }

    /// The backticked names of the section: the tools it says are available.
    fn listed(section: &str) -> BTreeSet<String> {
        section
            .split('`')
            .skip(1)
            .step_by(2)
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn every_registered_tool_is_listed_and_nothing_is_called_unavailable() {
        let section = all_declared().section(&everything());
        assert_eq!(listed(&section), everything(), "{section}");
        assert!(!section.contains("Indisponibles"), "{section}");
        assert!(!section.contains("pas prêt"), "{section}");
    }

    #[test]
    fn a_missing_source_is_named_with_its_reason_and_none_of_its_tools_is_offered() {
        let held = names(
            crate::TOOLS
                .iter()
                .map(|t| (*t).to_owned())
                .chain(crate::bridge::wire_names()),
        );
        let section = Declared::registry()
            .bridge(None)
            .thunderbird(Some(Undeclared::MailConfigInvalid))
            .n1(None)
            .owner_servers(&["files".to_owned()])
            .section(&held);
        assert_eq!(listed(&section), held, "{section}");
        let missing = section.split("Indisponibles").nth(1).unwrap();
        assert!(missing.contains("Thunderbird"), "{section}");
        assert!(missing.contains("configuration mail du prototype est illisible"));
        assert!(
            missing.contains("N1") && missing.contains("pas prêt"),
            "{section}"
        );
        assert!(missing.contains("« files »"), "{section}");
        assert!(!missing.contains("Assistant du prototype"), "{section}");
    }

    #[test]
    fn a_tool_a_ready_server_does_not_offer_is_named() {
        let mut held = everything();
        held.remove("mcp__poc__mail_read");
        let section = all_declared().section(&held);
        assert!(section.contains("« mcp__poc__mail_read »"), "{section}");
        assert!(!listed(&section).contains("mcp__poc__mail_read"));
    }

    #[test]
    fn a_coordinator_without_bridge_says_so() {
        let section = Declared::registry()
            .bridge(Some(Undeclared::NoBridge))
            .thunderbird(Some(Undeclared::NoBridge))
            .n1(Some(Undeclared::NoBridge))
            .section(&names(crate::TOOLS.iter().map(|t| (*t).to_owned())));
        assert!(section.contains("sans le pont du prototype"), "{section}");
    }
}
