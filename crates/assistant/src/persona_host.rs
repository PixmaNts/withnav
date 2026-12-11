//! The persona runtime: one session service per conversational persona, each started over that
//! persona's own composition (contract, agent, tool ceiling) and its own conversation database.
//!
//! A service applies one composition to every session it creates or resumes, children included,
//! so keeping the personas in separate services is what stops one persona's contract or tools
//! from reaching another's sessions: when the Coordinator's conversation runs, nothing of Budget's
//! composition is loaded into it, and the reverse. The harness has no per-session composition.
//!
//! Per persona: the composition (its seeded grants are its tool ceiling) and the MCP servers
//! those grants name (`persona_mcp`, reached as `config/persona-mcp.json` declares them;
//! `config.json`'s `mcp` is never started). Shared: the model
//! client cache, `config.json`, the permission rules and skill validations of
//! `data/withnav.db`, secrets and memory.
//!
//! The owner's words enter a persona session only as [`OwnerText`], which the crate builds after
//! authenticating the channel (the HTTP API's bearer or paired cookie, the Telegram owner and
//! group check). The text is then sent with the harness's owner source, the only one the model
//! sees as the owner's.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use assistant_engine::Engine;
use withnav_harness::agent::definitions::{AgentDefinition, AgentId, Agents};
use withnav_harness::agent::host::HostComposition;
use withnav_harness::error::ServerError;
use withnav_harness::provider::openai::ClientCache;
use withnav_harness::session::{NoHooks, Service, SessionConfig, SessionHooks, SessionId};

use crate::dirs::AssistantDirs;
use crate::grants::{PersonaGrants, SeededGrants};
use crate::host::{HostError, PermissionAsk, answer_and_wait, send_and_wait};
use crate::personas::{CONVERSATIONAL, Persona};

/// The harness source the owner's authenticated words carry. The harness knows no Telegram
/// source; the channel itself is recorded on the stored message, not in the session.
const OWNER_SOURCE: &str = "user:http";

/// Text the owner wrote, received over an authenticated channel. Only this crate builds one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerText(String);

impl OwnerText {
    /// Only after the channel authenticated the owner: the web host's Owner class (paired
    /// cookie, CSRF header, allowed Origin).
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
    /// Set when the turn stopped on a permission request: the session waits for the owner.
    pub permission: Option<PermissionAsk>,
    /// The tools the turn started calling; see [`crate::host::TurnEnd::tools_started`].
    pub tools_started: Vec<String>,
}

/// The four conversational personas, each with its own running session service.
pub struct PersonaHost {
    dirs: AssistantDirs,
    /// The Coordinator's own working folder, the only one holding skills.
    coordinator_workspace: PathBuf,
    services: BTreeMap<&'static str, (Persona, Service)>,
    model: Option<String>,
    /// Where every persona service's gate reads the persona's grants.
    grants: Arc<dyn PersonaGrants>,
}

impl PersonaHost {
    /// Starts one service per persona over `<data>/personas/<persona>.db`. `model` overrides
    /// every persona's model; without it a persona uses the model `config.json` assigns to its
    /// agent, then the default agent's (`assistant`). The Coordinator's engine tools work on
    /// `engine`.
    pub fn start(
        dirs: &AssistantDirs,
        model: Option<String>,
        engine: &Engine,
    ) -> Result<Self, HostError> {
        Self::start_only(dirs, model, &CONVERSATIONAL, engine)
    }

    /// [`PersonaHost::start`] for `personas` alone: the others get no service, so nothing of
    /// their composition, conversation database or MCP servers is opened. The Coordinator's
    /// shipped skills are installed and checked whichever personas start, since its workspace
    /// is where any of them would look for skills.
    pub fn start_only(
        dirs: &AssistantDirs,
        model: Option<String>,
        personas: &[Persona],
        engine: &Engine,
    ) -> Result<Self, HostError> {
        Self::start_with_grants(dirs, model, personas, engine, Arc::new(SeededGrants))
    }

    /// [`PersonaHost::start_only`] with the persona grants read from `grants` at each action
    /// instead of the seeded ones.
    pub fn start_with_grants(
        dirs: &AssistantDirs,
        model: Option<String>,
        personas: &[Persona],
        engine: &Engine,
        grants: Arc<dyn PersonaGrants>,
    ) -> Result<Self, HostError> {
        dirs.create()?;
        // A proposed workflow links to one of the host's conversational personas, whichever of
        // them get a service in this process.
        engine.set_personas(CONVERSATIONAL.iter().map(|p| p.id()));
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
        let coordinator_workspace = install_coordinator_skills(dirs, &root)?;
        let cache = Arc::new(ClientCache::new());
        let mut services = BTreeMap::new();
        for &persona in personas {
            // Only the Coordinator's sessions receive engine tools; another persona's service
            // has no hook installing any, whatever its grants say.
            let hooks: Arc<dyn SessionHooks> = if persona == Persona::Coordinator {
                Arc::new(crate::engine_tools::EngineHooks::new(
                    engine.clone(),
                    &coordinator_workspace,
                ))
            } else {
                Arc::new(NoHooks)
            };
            services.insert(
                persona.id(),
                (
                    persona,
                    start_persona(
                        dirs,
                        &root,
                        persona,
                        Arc::clone(&grants),
                        Arc::clone(&cache),
                        hooks,
                    )?,
                ),
            );
        }
        Ok(Self {
            dirs: dirs.clone(),
            coordinator_workspace,
            services,
            model,
            grants,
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
        service_composition(persona, Arc::clone(&self.grants))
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
        let service = self.service_of(persona)?;
        let model = self.model.clone();
        let workspace = self.workspace(persona);
        let agent = Some(persona.id());
        let id = match session {
            Some(id) => match service
                .create_or_resume_session_as(workspace, model.as_deref(), false, agent, Some(id))
                .await
            {
                Ok((id, _)) => id,
                Err(ServerError::SessionNotFound(_)) => service
                    .create_session_as(workspace, model.as_deref(), false, agent)
                    .await
                    .map_err(|e| HostError::NotStarted(Box::new(e.into())))?,
                Err(error) => return Err(HostError::NotStarted(Box::new(error.into()))),
            },
            None => service
                .create_session_as(workspace, model.as_deref(), false, agent)
                .await
                .map_err(|e| HostError::NotStarted(Box::new(e.into())))?,
        };
        let end = send_and_wait(service, id, OWNER_SOURCE, text.as_str(), timeout).await?;
        Ok(PersonaReply {
            session_id: id,
            outcome: end.outcome,
            text: end.text,
            permission: end.permission,
            tools_started: end.tools_started,
        })
    }

    /// Gives the owner's answer to the permission request `ask` that `persona`'s session
    /// `session` stopped on, and waits for the resumed turn. `allow` runs that one call once;
    /// otherwise the call is refused and the model reads the refusal. A session that was
    /// stopped since (a restart) or that waits on another request refuses the answer as stale.
    pub async fn answer_permission(
        &self,
        persona: Persona,
        session: SessionId,
        ask: &PermissionAsk,
        allow: bool,
        timeout: Duration,
    ) -> Result<PersonaReply, HostError> {
        use withnav_harness::agent::permissions::PermissionDecision;
        let service = self.service_of(persona)?;
        let decision = if allow {
            PermissionDecision::AllowOnce
        } else {
            PermissionDecision::Reject {
                message: Some("The owner declined this.".into()),
            }
        };
        let end = answer_and_wait(service, session, ask, decision, timeout).await?;
        Ok(PersonaReply {
            session_id: session,
            outcome: end.outcome,
            text: end.text,
            permission: end.permission,
            tools_started: end.tools_started,
        })
    }

    fn service_of(&self, persona: Persona) -> Result<&Service, HostError> {
        self.services
            .get(persona.id())
            .map(|(_, service)| service)
            .ok_or_else(|| HostError::NotStarted(Box::new(HostError::StreamEnded)))
    }

    /// The folder `persona`'s sessions work in. The Coordinator's holds its skills; the others
    /// share the assistant's workspace, which holds none.
    pub fn workspace(&self, persona: Persona) -> &std::path::Path {
        if persona == Persona::Coordinator {
            &self.coordinator_workspace
        } else {
            &self.dirs.workspace
        }
    }

    /// Stops every persona's sessions.
    pub async fn close(&self) {
        for (_, service) in self.services.values() {
            service.close_all().await;
        }
    }
}

/// One persona's session service over its own conversation database `<root>/<persona>.db`,
/// with the persona's composition and MCP scope.
fn start_persona(
    dirs: &AssistantDirs,
    root: &std::path::Path,
    persona: Persona,
    grants: Arc<dyn PersonaGrants>,
    cache: Arc<ClientCache>,
    hooks: Arc<dyn SessionHooks>,
) -> Result<Service, HostError> {
    let config = SessionConfig {
        history_db: root.join(format!("{}.db", persona.id())),
        ..dirs.session_config()
    };
    crate::persona_mcp::start_service(config, Some(persona), grants, cache, hooks)
}

/// The skills the Coordinator loads, by id, with their text. Embedded in the binary and written
/// out at every start, so an upgrade replaces them and a local edit does not survive.
pub const COORDINATOR_SKILLS: [(&str, &str); 1] = [(
    "workflow-authoring",
    include_str!("../assets/skills/workflow-authoring/SKILL.md"),
)];

/// Writes [`COORDINATOR_SKILLS`] under `<root>/coordinator/.agents/skills` and checks that the
/// harness's skill discovery, run as for a Coordinator session, finds exactly them. Anything
/// else (a `skills.paths` entry in `config.json`, a home inside a git checkout with its own
/// skills) refuses the start rather than offering the Coordinator instructions nobody vetted.
/// Returns the Coordinator's workspace.
fn install_coordinator_skills(
    dirs: &AssistantDirs,
    root: &std::path::Path,
) -> Result<PathBuf, HostError> {
    let workspace = root.join("coordinator");
    let skills = workspace.join(".agents").join("skills");
    let io = |path: &std::path::Path, error: std::io::Error| {
        HostError::Skills(format!("cannot write {}: {error}", path.display()))
    };
    for (id, text) in COORDINATOR_SKILLS {
        let dir = skills.join(id);
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&dir).map_err(|e| io(&dir, e))?;
        let path = dir.join("SKILL.md");
        let staged = dir.join(".SKILL.md.new");
        std::fs::write(&staged, text).map_err(|e| io(&staged, e))?;
        std::fs::rename(&staged, &path).map_err(|e| io(&path, e))?;
    }
    let settings = withnav_harness::settings::load(&dirs.config_dir)
        .map_err(|e| HostError::Skills(format!("cannot read config.json: {e}")))?;
    let found = withnav_harness::agent::skills::Skills::load(
        &dirs.session_config().rules_roots,
        &workspace,
        &settings,
    );
    let mut names: Vec<_> = found.listed().iter().map(|s| s.name.clone()).collect();
    names.sort();
    let mut expected: Vec<_> = COORDINATOR_SKILLS
        .iter()
        .map(|(id, _)| id.to_string())
        .collect();
    expected.sort();
    if names != expected || found.len() != expected.len() {
        return Err(HostError::Skills(format!(
            "the Coordinator would see skills {names:?}, expected {expected:?}; remove skills.paths \
             from config.json and keep the assistant's home outside a git checkout"
        )));
    }
    validate_coordinator_skills(dirs, &found)?;
    Ok(workspace)
}

/// The digest the harness gives a skill directory holding only `SKILL.md` with `text`: the
/// same framing as its skill snapshot (length-prefixed relative path, then length-prefixed
/// bytes, per file in path order).
fn shipped_digest(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    let path = "SKILL.md";
    hasher.update((path.len() as u64).to_be_bytes());
    hasher.update(path.as_bytes());
    hasher.update((text.len() as u64).to_be_bytes());
    hasher.update(text.as_bytes());
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

/// Records the owner's validation of each shipped Coordinator skill, bound to its location and
/// to the digest of the exact bytes embedded in this binary. Installing the binary is the
/// owner's approval of what it ships; a directory holding anything more than the shipped file
/// has another digest and refuses the start, so the validation never covers foreign content.
/// A validation of the same content the owner revoked stays revoked: the Coordinator is then
/// refused the skill rather than re-approved behind the owner's back.
fn validate_coordinator_skills(
    dirs: &AssistantDirs,
    found: &withnav_harness::agent::skills::Skills,
) -> Result<(), HostError> {
    use withnav_harness::permission::store::PermissionStore;
    use withnav_harness::permission::validation::ValidationKind;
    let failed = |e: withnav_harness::permission::store::Error| {
        HostError::Skills(format!("skill validation: {e}"))
    };
    let store = PermissionStore::open(&dirs.data_dir).map_err(failed)?;
    let existing = store.list_validations().map_err(failed)?;
    for (id, text) in COORDINATOR_SKILLS {
        let snapshot = found.snapshot(id).map_err(HostError::Skills)?;
        let shipped = shipped_digest(text);
        if snapshot.hash != shipped {
            return Err(HostError::Skills(format!(
                "{} holds more than the shipped skill {id}; remove the extra files",
                snapshot.location
            )));
        }
        let revoked = existing.iter().any(|v| {
            v.kind == ValidationKind::Skill
                && v.location == snapshot.location
                && v.content_sha256 == shipped
                && v.revoked_at.is_some()
        });
        if !revoked {
            store
                .validate(ValidationKind::Skill, id, &snapshot.location, &shipped)
                .map_err(failed)?;
        }
    }
    Ok(())
}

/// `persona`'s composition, with the configured default agent ([`crate::profile::AGENT`]) as a
/// second name for the persona's own agent. Every service reads the assistant's one
/// `config.json`, whose `default_agent` must exist in each roster for sessions to start and for
/// a persona without its own model assignment to fall back to the default agent's model. The
/// alias has the persona's own prompt; the contract and the tool ceiling belong to the service,
/// so nothing of another persona or of the mail assistant comes with it. Sessions are always
/// created as the persona's agent.
pub(crate) fn service_composition(
    persona: Persona,
    grants: Arc<dyn PersonaGrants>,
) -> Arc<HostComposition> {
    let mut host = (*persona.composition(grants)).clone();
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
    use serde_json::json;

    #[test]
    fn each_service_composition_is_its_personas_alone() {
        for persona in CONVERSATIONAL {
            let host = service_composition(persona, Arc::new(SeededGrants));
            let own = persona.composition(Arc::new(SeededGrants));
            assert!(host.gate.is_some());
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

    fn home() -> (tempfile::TempDir, AssistantDirs, Engine) {
        let root = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(&root.path().join("assistant")).unwrap();
        dirs.create().unwrap();
        let engine = Engine::open(dirs.engine_db()).unwrap();
        (root, dirs, engine)
    }

    fn validations(
        dirs: &AssistantDirs,
    ) -> Vec<withnav_harness::permission::validation::Validation> {
        withnav_harness::permission::store::PermissionStore::open(&dirs.data_dir)
            .unwrap()
            .list_validations()
            .unwrap()
    }

    // Given a fresh home
    // When the persona host starts twice
    // Then only the Coordinator's workspace holds the shipped skill, validated once for its
    //   exact content, and the shared workspace holds none
    #[tokio::test]
    async fn the_shipped_skill_is_installed_and_validated_for_the_coordinator_only() {
        let (_root, dirs, engine) = home();
        for _ in 0..2 {
            let host = PersonaHost::start(&dirs, None, &engine).unwrap();
            host.close().await;
        }
        let host = PersonaHost::start(&dirs, None, &engine).unwrap();
        let settings = withnav_harness::settings::load(&dirs.config_dir).unwrap();
        let roots = dirs.session_config().rules_roots;
        for persona in CONVERSATIONAL {
            let found = withnav_harness::agent::skills::Skills::load(
                &roots,
                host.workspace(persona),
                &settings,
            );
            assert_eq!(
                found.is_empty(),
                persona != Persona::Coordinator,
                "{persona:?}"
            );
        }
        host.close().await;
        let all = validations(&dirs);
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0].name, "workflow-authoring");
        assert_eq!(
            all[0].content_sha256,
            shipped_digest(COORDINATOR_SKILLS[0].1)
        );
    }

    // Given a fresh home
    // When only the Coordinator is started
    // Then it alone has a service and a conversation database, in its own workspace with its
    //   validated skill, and closing the host drains it
    #[tokio::test]
    async fn starting_the_coordinator_alone_opens_nothing_of_the_other_personas() {
        let (_root, dirs, engine) = home();
        let host = PersonaHost::start_only(&dirs, None, &[Persona::Coordinator], &engine).unwrap();
        for persona in CONVERSATIONAL {
            assert_eq!(
                host.service(persona).is_some(),
                persona == Persona::Coordinator,
                "{persona:?}"
            );
            assert_eq!(
                dirs.data_dir
                    .join(format!("personas/{}.db", persona.id()))
                    .exists(),
                persona == Persona::Coordinator,
                "{persona:?}"
            );
        }
        assert_eq!(
            host.workspace(Persona::Coordinator),
            dirs.data_dir.join("personas/coordinator")
        );
        assert_eq!(validations(&dirs).len(), 1);
        let service = host.service(Persona::Coordinator).unwrap().clone();
        let id = service
            .create_session_as(
                host.workspace(Persona::Coordinator),
                None,
                false,
                Some(Persona::Coordinator.id()),
            )
            .await;
        host.close().await;
        if let Ok(id) = id {
            assert!(service.session_handle(id).is_none());
        }
    }

    // Given a file added next to the shipped skill, or a configured skills path
    // When the persona host starts
    // Then it refuses, and validates nothing
    #[tokio::test]
    async fn foreign_skill_content_refuses_the_start() {
        let (_root, dirs, engine) = home();
        PersonaHost::start(&dirs, None, &engine)
            .unwrap()
            .close()
            .await;
        let extra = dirs
            .data_dir
            .join("personas/coordinator/.agents/skills/workflow-authoring/extra.md");
        std::fs::write(&extra, "do something else").unwrap();
        assert!(matches!(
            PersonaHost::start(&dirs, None, &engine),
            Err(HostError::Skills(_))
        ));
        std::fs::remove_file(&extra).unwrap();

        let (_root, dirs, engine) = home();
        let other = dirs.data_dir.join("other-skills/rogue");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(
            other.join("SKILL.md"),
            "---\nname: rogue\ndescription: Not shipped.\n---\nDo things.",
        )
        .unwrap();
        std::fs::write(
            dirs.config_dir.join("config.json"),
            json!({"skills": {"paths": [other.parent().unwrap()]}}).to_string(),
        )
        .unwrap();
        assert!(matches!(
            PersonaHost::start(&dirs, None, &engine),
            Err(HostError::Skills(why)) if why.contains("rogue")
        ));
        assert!(validations(&dirs).is_empty());
    }

    // Given the owner revoked the shipped skill's validation
    // When the persona host starts again
    // Then the validation stays revoked
    #[tokio::test]
    async fn a_revoked_validation_is_not_renewed() {
        let (_root, dirs, engine) = home();
        PersonaHost::start(&dirs, None, &engine)
            .unwrap()
            .close()
            .await;
        let store =
            withnav_harness::permission::store::PermissionStore::open(&dirs.data_dir).unwrap();
        let id = validations(&dirs)[0].id;
        assert!(store.revoke_validation(id).unwrap());
        PersonaHost::start(&dirs, None, &engine)
            .unwrap()
            .close()
            .await;
        let all = validations(&dirs);
        assert_eq!(all.len(), 1);
        assert!(all[0].revoked_at.is_some());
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
