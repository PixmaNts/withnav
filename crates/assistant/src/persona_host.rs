//! The persona runtime: one session service per conversational persona, each started over that
//! persona's own composition (contract, agent, tool ceiling) and its own conversation database.
//!
//! A service applies one composition to every session it creates or resumes, children included,
//! so keeping the personas in separate services is what stops one persona's contract or tools
//! from reaching another's sessions: when the Coordinator's conversation runs, nothing of Budget's
//! composition is loaded into it, and the reverse. The model client cache is the only shared part.
//!
//! The owner's words enter a persona session only as [`OwnerText`], which the crate builds after
//! authenticating the channel (the HTTP API's bearer or paired cookie, the Telegram owner and
//! group check). The text is then sent with the harness's owner source, the only one the model
//! sees as the owner's.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use withnav_harness::agent::definitions::{AgentDefinition, AgentId, Agents};
use withnav_harness::agent::host::HostComposition;
use withnav_harness::error::ServerError;
use withnav_harness::provider::openai::ClientCache;
use withnav_harness::session::{NoHooks, Service, SessionConfig, SessionId};

use crate::dirs::AssistantDirs;
use crate::host::{HostError, send_and_wait};
use crate::personas::{CONVERSATIONAL, Persona};

/// The harness source the owner's authenticated words carry. The harness knows no Telegram
/// source; the channel itself is recorded on the stored message, not in the session.
const OWNER_SOURCE: &str = "user:http";

/// Text the owner wrote, received over an authenticated channel. Only this crate builds one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerText(String);

impl OwnerText {
    pub(crate) fn authenticated(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One persona's answer to the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaReply {
    /// The persona's conversation, to continue next time.
    pub session_id: SessionId,
    pub outcome: String,
    pub text: String,
}

/// The four conversational personas, each with its own running session service.
pub struct PersonaHost {
    dirs: AssistantDirs,
    services: BTreeMap<&'static str, (Persona, Service)>,
    model: Option<String>,
}

impl PersonaHost {
    /// Starts one service per persona over `<data>/personas/<persona>.db`. `model` overrides
    /// every persona's model; without it a persona uses the model `config.json` assigns to its
    /// agent, then the default agent's (`assistant`).
    pub fn start(dirs: &AssistantDirs, model: Option<String>) -> Result<Self, HostError> {
        dirs.create()?;
        let root = Self::history_dir(dirs);
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
            .create(&root)
            .map_err(|source| crate::dirs::DirsError::Create {
                path: root.clone(),
                source,
            })?;
        let cache = Arc::new(ClientCache::new());
        let mut services = BTreeMap::new();
        for persona in CONVERSATIONAL {
            let config = SessionConfig {
                history_db: root.join(format!("{}.db", persona.id())),
                ..dirs.session_config()
            };
            let service = Service::with_composition(
                config,
                Arc::new(NoHooks),
                service_composition(persona),
                Arc::clone(&cache),
            )?;
            services.insert(persona.id(), (persona, service));
        }
        Ok(Self {
            dirs: dirs.clone(),
            services,
            model,
        })
    }

    fn history_dir(dirs: &AssistantDirs) -> PathBuf {
        dirs.data_dir.join("personas")
    }

    pub fn service(&self, persona: Persona) -> Option<&Service> {
        self.services.get(persona.id()).map(|(_, service)| service)
    }

    /// The composition `persona`'s sessions run with.
    pub fn composition(&self, persona: Persona) -> Arc<HostComposition> {
        service_composition(persona)
    }

    /// Continues `persona`'s conversation `session` (a new one when `None`, or when it is no
    /// longer stored), sends `text` as the owner's and waits for the turn to end.
    pub async fn converse(
        &self,
        persona: Persona,
        session: Option<SessionId>,
        text: &OwnerText,
        timeout: Duration,
    ) -> Result<PersonaReply, HostError> {
        let (_, service) = self
            .services
            .get(persona.id())
            .ok_or(HostError::StreamEnded)?;
        let model = self.model.clone();
        let workspace = &self.dirs.workspace;
        let agent = Some(persona.id());
        let id = match session {
            Some(id) => match service
                .create_or_resume_session_as(workspace, model.as_deref(), false, agent, Some(id))
                .await
            {
                Ok((id, _)) => id,
                Err(ServerError::SessionNotFound(_)) => {
                    service
                        .create_session_as(workspace, model.as_deref(), false, agent)
                        .await?
                }
                Err(error) => return Err(error.into()),
            },
            None => {
                service
                    .create_session_as(workspace, model.as_deref(), false, agent)
                    .await?
            }
        };
        let (outcome, text) =
            send_and_wait(service, id, OWNER_SOURCE, text.as_str(), timeout).await?;
        Ok(PersonaReply {
            session_id: id,
            outcome,
            text,
        })
    }

    /// Stops every persona's sessions.
    pub async fn close(&self) {
        for (_, service) in self.services.values() {
            service.close_all().await;
        }
    }
}

/// `persona`'s composition, with the configured default agent ([`crate::profile::AGENT`]) as a
/// second name for the persona's own agent. Every service reads the assistant's one
/// `config.json`, whose `default_agent` must exist in each roster for sessions to start and for
/// a persona without its own model assignment to fall back to the default agent's model. The
/// alias has the persona's own prompt; the contract and the tool ceiling belong to the service,
/// so nothing of another persona or of the mail assistant comes with it. Sessions are always
/// created as the persona's agent.
fn service_composition(persona: Persona) -> Arc<HostComposition> {
    let mut host = (*persona.composition()).clone();
    if let Some(agents) = &host.agents {
        let own = agents
            .get(persona.id())
            .expect("a persona's roster has its agent")
            .clone();
        let alias = AgentDefinition {
            id: AgentId::parse(crate::profile::AGENT).expect("a valid agent id"),
            ..(*own).clone()
        };
        host.agents = Some(Arc::new(Agents::from_definitions([(*own).clone(), alias])));
    }
    Arc::new(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_service_composition_is_its_personas_alone() {
        for persona in CONVERSATIONAL {
            let host = service_composition(persona);
            let own = persona.composition();
            assert_eq!(host.contract, own.contract);
            assert_eq!(host.tools, own.tools);
            let agents = host.agents.as_ref().unwrap();
            let names: Vec<_> = agents.all().map(|a| a.id.to_string()).collect();
            assert_eq!(names.len(), 2, "{names:?}");
            let alias = agents.get(crate::profile::AGENT).unwrap();
            assert_eq!(alias.prompt, agents.get(persona.id()).unwrap().prompt);
            for other in CONVERSATIONAL.into_iter().filter(|p| *p != persona) {
                assert!(agents.get(other.id()).is_none());
            }
        }
    }

    #[test]
    fn the_owner_source_is_the_owners_in_the_harness() {
        assert!(withnav_client_api_is_captain(OWNER_SOURCE));
    }

    fn withnav_client_api_is_captain(source: &str) -> bool {
        withnav_harness::bus::command::Command {
            command_id: ulid::Ulid::generate(),
            session_id: ulid::Ulid::generate(),
            source_actor_id: source.into(),
            target_actor_id: withnav_harness::bus::event::ROOT_ACTOR_ID.into(),
            mode: withnav_harness::bus::command::DeliveryMode::NextTurn,
            content: vec![],
            created_at: std::time::SystemTime::now(),
        }
        .from_captain()
    }
}
