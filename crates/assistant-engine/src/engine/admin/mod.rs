//! Administration: reading and rewriting the provider catalogue and the role assignments.
//!
//! The documents live in the engine's `setting` table, which is the truth: an accepted write is
//! stored, then written by the host into `config/models.json` and `config/config.json`, and both
//! files are written again from the database at each start. A write sends the whole document and
//! replaces the previous one. Keys and providers are only reached through [`AdminEnvironment`].

use assistant_core::time::instant;
use std::collections::BTreeMap;
use std::sync::Arc;

use assistant_api::admin::{
    AdminAssignment, AdminChange, AdminConnectionTest, AdminDiscoveredModel, AdminDiscovery,
    AdminModel, AdminModelUsage, AdminProvider, AdminState,
};
use assistant_core::admin::{Assignments, Catalogue, Checked};
use serde_json::Value;

use super::{Engine, EngineError};
use crate::ports::admin::{AdminEnvironment, PersonaEditBatch, PersonaEdits};

/// A read-only replacement plan, including consumers that must stay pinned.
use assistant_api::admin::{ReplacementExclusion, ReplacementPreview};

mod replacement;
pub(super) use replacement::ReplacementUndo;
pub use replacement::ReplacementWrite;

/// What an administration write came to.
#[derive(Clone, Debug, PartialEq)]
pub enum AdminWrite {
    /// Committed at the new revision, with the state the caller can show as it is now.
    Applied(Box<AdminState>),
    /// Someone wrote settings since the caller read them: nothing was written. The state is the
    /// fresh one, so the screen can show what changed instead of silently overwriting it.
    Stale(Box<AdminState>),
    /// Refused before anything was stored, one diagnostic per problem at its pointer.
    Refused(Vec<assistant_api::web::Diagnostic>),
    /// The host has no administration environment: a home served without the files it would write.
    Unavailable,
}

/// The consents a catalogue write carries.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CatalogueConsent {
    /// A connection with a usable credential may point at another address, or name another
    /// environment variable: the edits that could send an existing secret somewhere else.
    pub redirect: bool,
}

impl CatalogueConsent {
    /// The redirection is consented to.
    pub const REDIRECT: Self = Self { redirect: true };
}

/// What a key write came to.
#[derive(Clone, Debug, PartialEq)]
pub enum AdminKeyOutcome {
    /// Stored (or cleared): the new credential state, never the key.
    Stored {
        credential: String,
        replaced: bool,
    },
    Cleared,
    /// The stored key is not the one the caller wanted to clear: it was left.
    Changed,
    /// The connection does not exist, or has no key to clear.
    Missing,
    /// The host refused: its message names the path or the permission problem, never a secret.
    Failed(String),
    Unavailable,
}

impl Engine {
    /// The model a new workflow version's `decide` step without one runs on: the owner's
    /// configured choice when the stored assignments name one, the built-in default otherwise
    /// (also when the stored document cannot be read, so a proposal is never blocked by it).
    pub(crate) fn workflow_decision_model(&self) -> String {
        self.store
            .read_admin()
            .ok()
            .and_then(|stored| stored.documents)
            .and_then(|(_, assignments)| assignments.workflow_decision)
            .unwrap_or_else(|| assistant_core::definitions::DEFAULT_DECISION_MODEL.to_owned())
    }

    /// Give the host's administration environment ([`AdminEnvironment`]): the files to materialise
    /// into, the credential store, the personas' model choices. Without it, a home can still serve
    /// but cannot be administered from the app.
    pub fn set_admin_environment(&self, environment: Arc<dyn AdminEnvironment>) {
        *self.admin.write().unwrap_or_else(|e| e.into_inner()) = Some(environment);
    }

    fn admin(&self) -> Option<Arc<dyn AdminEnvironment>> {
        self.admin.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The administration state as the screen shows it, files included.
    pub fn admin_state(&self) -> Result<AdminState, EngineError> {
        let stored = self.store.read_admin()?;
        let saved = stored.documents.is_some();
        let (catalogue, assignments) = stored.documents.unwrap_or_default();
        let environment = self.admin();
        // Before the first save the files are the runtime's own: nothing they could disagree with.
        let files_in_sync = !saved
            || environment.as_deref().is_none_or(|environment| {
                environment.documents_match(&catalogue.materialised(), &assignments.materialised())
            });
        let personas = environment
            .as_deref()
            .map(|environment| environment.persona_models())
            .unwrap_or_default();
        let used = UsedAliases::collect(&assignments, &catalogue, &personas);
        let models = self
            .store
            .workflows_needing_models()
            .unwrap_or_default()
            .into_iter()
            .map(|(workflow, alias)| (alias, workflow))
            .fold(
                BTreeMap::<String, Vec<String>>::new(),
                |mut map, (alias, workflow)| {
                    map.entry(alias).or_default().push(workflow);
                    map
                },
            );
        let last_change = self.store.last_admin_change()?.map(|change| AdminChange {
            revision: change.revision,
            at: instant::text_or_empty(change.at_ms),
            actor: change.actor,
        });
        let models = models_of(&catalogue, &used, &models, environment.as_deref());
        let snapshots = self.store.discovery_snapshots()?;
        let gone_models = models
            .iter()
            .filter(|model| {
                snapshots
                    .get(&model.provider)
                    .is_some_and(|snapshot| snapshot.lost.contains(&model.model))
            })
            .map(|model| assistant_api::admin::GoneModel {
                alias: model.alias.clone(),
                provider: model.provider.clone(),
                model: model.model.clone(),
                used_by: model.used_by.clone(),
            })
            .collect();
        Ok(AdminState {
            revision: stored.revision,
            providers: providers(&catalogue, environment.clone()),
            models,
            gone_models,
            agents: assignments
                .agents
                .iter()
                .map(|(role, assignment)| AdminAssignment {
                    role: role.clone(),
                    model: assignment.model.clone(),
                    variant: assignment.variant.clone(),
                })
                .collect(),
            layers: assignments
                .layers
                .iter()
                .map(|(layer, assignment)| AdminAssignment {
                    role: layer.clone(),
                    model: assignment.model.clone(),
                    variant: assignment.variant.clone(),
                })
                .collect(),
            default_agent: assignments.default_agent.clone(),
            last_change,
            files_in_sync,
            workflow_decision: assignments.workflow_decision.clone(),
            workflow_decision_default: assistant_core::definitions::DEFAULT_DECISION_MODEL
                .to_owned(),
        })
    }

    /// Replace the catalogue document at `expected`. The host re-parses the materialised bytes with
    /// the runtime's own parser before they are written, so a catalogue the runtime would refuse is
    /// never installed; when that happens its message is returned as a single refusal.
    pub async fn write_catalogue(
        &self,
        expected: u64,
        document: Value,
        consent: CatalogueConsent,
    ) -> Result<AdminWrite, EngineError> {
        let Some(environment) = self.admin() else {
            return Ok(AdminWrite::Unavailable);
        };
        let catalogue = match Catalogue::check(document) {
            Checked::Ok(catalogue) => catalogue,
            Checked::Invalid(errors) => return Ok(AdminWrite::Refused(errors)),
        };
        let stored = self.store.read_admin()?;
        let (stored_catalogue, assignments) = stored.documents.unwrap_or_default();
        // A connection whose `headers` the document omits keeps the ones already stored: the screen
        // shows header names but never their values, so it cannot send them back, and a save must
        // not drop a header the owner set by hand.
        let catalogue = catalogue.with_kept_headers(&stored_catalogue);
        let errors = catalogue.validate();
        if !errors.is_empty() {
            return Ok(AdminWrite::Refused(errors));
        }
        let broken = assignments.validate_against(&catalogue);
        if !broken.is_empty() {
            return Ok(AdminWrite::Refused(broken));
        }
        // A model a persona or an approved workflow names cannot vanish either: that would leave a
        // persona unable to start, or a workflow whose decision model no longer resolves.
        let removed = broken_consumers(
            &stored_catalogue,
            &catalogue,
            environment.as_ref(),
            &self.store,
        )?;
        if !removed.is_empty() {
            return Ok(AdminWrite::Refused(removed));
        }
        let redirected = redirected_providers(&stored_catalogue, &catalogue, environment.as_ref());
        if !redirected.is_empty() && !consent.redirect {
            return Ok(AdminWrite::Refused(
                redirected
                    .into_iter()
                    .map(|(provider, field)| {
                        diagnostic(
                            "redirect_unconfirmed",
                            &format!("/providers/{provider}/{field}"),
                            format!(
                                "{provider} has a usable key (stored, or in its environment \
                                 variable) or a stored header, and this edit would send it somewhere it was not sent \
                                 before; confirm that this connection may use it"
                            ),
                        )
                    })
                    .collect(),
            ));
        }
        self.commit(expected, catalogue, assignments, environment.as_ref(), None)
            .await
    }

    /// Replace the assignments document at `expected`.
    pub async fn write_assignments(
        &self,
        expected: u64,
        document: Value,
    ) -> Result<AdminWrite, EngineError> {
        let Some(environment) = self.admin() else {
            return Ok(AdminWrite::Unavailable);
        };
        let assignments = match Assignments::check(document) {
            Checked::Ok(assignments) => assignments,
            Checked::Invalid(errors) => return Ok(AdminWrite::Refused(errors)),
        };
        let (catalogue, _) = self.store.read_admin()?.documents.unwrap_or_default();
        let errors = assignments.validate_against(&catalogue);
        if !errors.is_empty() {
            return Ok(AdminWrite::Refused(errors));
        }
        self.commit(expected, catalogue, assignments, environment.as_ref(), None)
            .await
    }

    /// Take the model assigned to `role` out of the stored assignments, as an owner's write of the
    /// whole document. `false` when the document names none, and nothing is then written.
    ///
    /// # Errors
    /// Why the write was not accepted.
    pub async fn remove_agent_assignment(&self, role: &str) -> Result<bool, EngineError> {
        // Another save may come in between; each try reads the document again.
        for _ in 0..3 {
            let stored = self.store.read_admin()?;
            let Some((_, mut assignments)) = stored.documents else {
                return Ok(false);
            };
            if assignments.agents.remove(role).is_none() {
                return Ok(false);
            }
            let document = serde_json::to_value(&assignments)
                .map_err(|error| EngineError::Store(error.to_string()))?;
            match self.write_assignments(stored.revision, document).await? {
                AdminWrite::Applied(_) => return Ok(true),
                AdminWrite::Stale(_) => {}
                AdminWrite::Refused(errors) => {
                    let reasons: Vec<_> = errors.into_iter().map(|e| e.message).collect();
                    return Err(EngineError::Store(reasons.join("; ")));
                }
                AdminWrite::Unavailable => {
                    return Err(EngineError::Store("no administration is available".into()));
                }
            }
        }
        Err(EngineError::Store("the assignments keep changing".into()))
    }

    /// Store one connection's key once. Replacing the key of the same connection is a rotation and
    /// needs nothing more; moving a stored key to another address is consented to where that
    /// address changes, never here.
    pub fn store_admin_key(
        &self,
        provider: &str,
        key: &str,
    ) -> Result<AdminKeyOutcome, EngineError> {
        let Some(environment) = self.admin() else {
            return Ok(AdminKeyOutcome::Unavailable);
        };
        let (catalogue, _) = self.store.read_admin()?.documents.unwrap_or_default();
        if !catalogue.providers.contains_key(provider) {
            // A key belongs to a declared connection: storing one for a name the catalogue does not
            // hold would leave a secret nothing uses and the screen cannot show.
            return Ok(AdminKeyOutcome::Missing);
        }
        if key.trim().is_empty() {
            return Ok(AdminKeyOutcome::Missing);
        }
        if key.len() > 4_096 || key.chars().any(char::is_control) {
            return Ok(AdminKeyOutcome::Failed(
                "a key holds no control character and at most 4096 bytes".into(),
            ));
        }
        match environment.store_key(provider, key.trim()) {
            Ok(replaced) => Ok(AdminKeyOutcome::Stored {
                credential: assistant_api::admin::CredentialState::Stored
                    .as_str()
                    .to_owned(),
                replaced,
            }),
            Err(error) => Ok(AdminKeyOutcome::Failed(error)),
        }
    }

    /// Remove one connection's stored key, or only the key `only` when it is given. The environment
    /// variable the connection may name keeps working.
    pub fn clear_admin_key(
        &self,
        provider: &str,
        only: Option<&str>,
    ) -> Result<AdminKeyOutcome, EngineError> {
        let Some(environment) = self.admin() else {
            return Ok(AdminKeyOutcome::Unavailable);
        };
        match environment.clear_key(provider, only.map(str::trim)) {
            Ok(true) => Ok(AdminKeyOutcome::Cleared),
            Ok(false) if only.is_some() => Ok(AdminKeyOutcome::Changed),
            Ok(false) => Ok(AdminKeyOutcome::Missing),
            Err(error) => Ok(AdminKeyOutcome::Failed(error)),
        }
    }

    /// What one connection announces, recording only successful refreshes.
    pub async fn discover_models(&self, provider: &str) -> Result<AdminDiscovery, EngineError> {
        let Some(environment) = self.admin() else {
            return Err(EngineError::Invalid(vec![unavailable()]));
        };
        let (catalogue, _) = self.store.read_admin()?.documents.unwrap_or_default();
        let Some(entry) = catalogue.providers.get(provider).cloned() else {
            return Err(EngineError::Invalid(vec![diagnostic(
                "unknown_provider",
                "/provider",
                format!("no connection {provider}"),
            )]));
        };
        let declared: std::collections::BTreeSet<String> = catalogue
            .models
            .iter()
            .filter(|model| model.provider == provider)
            .map(|model| model.alias())
            .collect();
        let announced = environment
            .discover(provider, &entry)
            .await
            .map_err(host_error)?;
        // The document decides, never the connection's id: an id is a free label, and OpenRouter's
        // own listing is authoritative metadata, unlike an alias on a proxy.
        let proxy = entry.is_proxy();
        let snapshot = self
            .store
            .save_discovery(
                provider.to_owned(),
                announced.iter().map(|model| model.id.clone()).collect(),
                self.clock_now_ms()?,
            )
            .await?;
        let models = announced
            .into_iter()
            .map(|model| AdminDiscoveredModel {
                declared: declared.contains(&format!("{provider}/{}", model.id)),
                prefix: model
                    .id
                    .split_once('/')
                    .or_else(|| model.id.split_once('-'))
                    .map_or_else(|| model.id.clone(), |(prefix, _)| prefix.to_owned()),
                id: model.id,
                context_window: if proxy { None } else { model.context_window },
                proxy_context_window: if proxy { model.context_window } else { None },
                max_output_tokens: if proxy { None } else { model.max_output_tokens },
                supports_tools: !proxy && model.supports_tools,
                effort_tiers: if proxy { vec![] } else { model.effort_tiers },
            })
            .collect();
        Ok(AdminDiscovery {
            provider: provider.to_owned(),
            ok: true,
            status: None,
            error: None,
            models,
            new: snapshot.new,
            gone: snapshot.gone,
            fetched_at: Some(instant::text_or_empty(snapshot.fetched_at_ms)),
        })
    }

    /// Test one connection: one request for its model list, nothing inferred, nothing stored.
    pub async fn test_connection(
        &self,
        provider: &str,
    ) -> Result<AdminConnectionTest, EngineError> {
        let Some(environment) = self.admin() else {
            return Err(EngineError::Invalid(vec![unavailable()]));
        };
        let (catalogue, _) = self.store.read_admin()?.documents.unwrap_or_default();
        let Some(entry) = catalogue.providers.get(provider).cloned() else {
            return Err(EngineError::Invalid(vec![diagnostic(
                "unknown_provider",
                "/provider",
                format!("no connection {provider}"),
            )]));
        };
        Ok(environment.test_connection(provider, &entry).await)
    }

    /// Validate the owner's replacement choice and report where the source model is used.
    pub fn preview_model_replacement(
        &self,
        from: &str,
        to: &str,
        variant: Option<&str>,
    ) -> Result<ReplacementPreview, EngineError> {
        let (catalogue, assignments) = self.store.read_admin()?.documents.unwrap_or_default();
        let invalid =
            |code, path, message| EngineError::Invalid(vec![diagnostic(code, path, message)]);
        let source = catalogue
            .models
            .iter()
            .find(|model| model.alias() == from)
            .ok_or_else(|| {
                invalid(
                    "unknown_model",
                    "/alias",
                    "the source alias is not declared",
                )
            })?;
        let target = catalogue
            .models
            .iter()
            .find(|model| model.alias() == to)
            .ok_or_else(|| {
                invalid(
                    "unknown_model",
                    "/to",
                    "the replacement alias is not declared",
                )
            })?;
        if source.api != target.api {
            return Err(invalid(
                "wrong_api",
                "/to",
                "the replacement alias must use the same API kind",
            ));
        }
        if !catalogue.usable_as(to, source.api) {
            return Err(invalid(
                "disabled_model",
                "/to",
                "the replacement alias or its connection is disabled",
            ));
        }
        let assignments = replacement::replaced(assignments, from, to, variant);
        let diagnostics = assignments.validate_against(&catalogue);
        if !diagnostics.is_empty() {
            return Err(EngineError::Invalid(diagnostics));
        }
        let mut usage = self.admin_model_usage(from)?;
        let now = self.now_ms();
        let mut not_changed = Vec::new();
        for (workflow, model, instant) in self.store.workflow_model_uses()? {
            if model == from && instant.is_some_and(|instant| instant <= now) {
                usage.workflows.retain(|id| id != &workflow);
                if !not_changed
                    .iter()
                    .any(|entry: &ReplacementExclusion| entry.workflow == workflow)
                {
                    not_changed.push(ReplacementExclusion {
                        workflow,
                        reason: "one_shot_past",
                    });
                }
            }
        }
        // A version of the replacement would take the place of what waits, and lose it unsaid.
        for waiting in self.store.open_proposals()? {
            if waiting.kind == "workflow"
                && let Some(workflow) = waiting.target
                && usage.workflows.contains(&workflow)
            {
                usage.workflows.retain(|id| id != &workflow);
                not_changed.push(ReplacementExclusion {
                    workflow,
                    reason: "proposal_waiting",
                });
            }
        }
        usage.workflows.dedup();
        Ok(ReplacementPreview { usage, not_changed })
    }

    /// Everything that would break if `alias` were removed: the roles, personas and workflows that
    /// name it right now. Asked before a removal, so an administrative edit never silently
    /// invalidates an approved workflow.
    pub fn admin_model_usage(&self, alias: &str) -> Result<AdminModelUsage, EngineError> {
        let (_, assignments) = self.store.read_admin()?.documents.unwrap_or_default();
        let roles = assignments
            .agents
            .iter()
            .map(|(role, assignment)| (format!("agents.{role}"), assignment))
            .chain(
                assignments
                    .layers
                    .iter()
                    .map(|(layer, assignment)| (format!("layers.{layer}"), assignment)),
            )
            .filter(|(_, assignment)| assignment.model == alias)
            .map(|(name, _)| name)
            .chain(
                (assignments.workflow_decision.as_deref() == Some(alias))
                    .then(|| "workflow_decision".to_owned()),
            )
            .collect();
        let personas = self
            .admin()
            .map(|environment| environment.persona_models())
            .unwrap_or_default()
            .into_iter()
            .filter(|persona| persona.model == alias)
            .map(|persona| persona.persona)
            .collect();
        let workflows = self
            .store
            .workflows_needing_models()?
            .into_iter()
            .filter(|(_, needed)| needed == alias)
            .map(|(workflow, _)| workflow)
            .collect();
        let conversations = self
            .admin()
            .map(|environment| environment.conversations_on(alias))
            .unwrap_or(0);
        Ok(AdminModelUsage {
            alias: alias.to_owned(),
            roles,
            personas,
            workflows,
            conversations,
        })
    }

    /// Save one accepted pair: check it with the runtime's rules, store it, then write it to the
    /// files. A save cut off before the files are written is completed at the next start.
    async fn commit(
        &self,
        expected: u64,
        catalogue: Catalogue,
        assignments: Assignments,
        environment: &dyn AdminEnvironment,
        personas: Option<Box<dyn PersonaEditBatch + '_>>,
    ) -> Result<AdminWrite, EngineError> {
        let materialised = (catalogue.materialised(), assignments.materialised());
        if let Err(error) = environment.validate_documents(&materialised.0, &materialised.1) {
            return Ok(AdminWrite::Refused(vec![diagnostic(
                "runtime_refused",
                "",
                error,
            )]));
        }
        // Held until the files are written, so two saves never write them out of order.
        let _save = self.admin_saves.lock().await;
        let stored = self
            .store
            .write_admin(expected, &catalogue, &assignments, self.now_ms())
            .await?;
        if !stored {
            return Ok(AdminWrite::Stale(Box::new(self.admin_state()?)));
        }
        let written = environment
            .install_documents(&materialised.0, &materialised.1)
            .and_then(|()| personas.map_or(Ok(()), |batch| batch.publish()));
        // It is saved: the state says the files are out of date, and the next start writes them.
        if let Err(error) = written {
            tracing::error!(%error, "saved, but the files could not all be written");
        }
        Ok(AdminWrite::Applied(Box::new(self.admin_state()?)))
    }

    /// Write the runtime files from what the database holds, at start.
    pub fn write_admin_files(&self, environment: &dyn AdminEnvironment) -> Result<(), EngineError> {
        let Some((catalogue, assignments)) = self.store.read_admin()?.documents else {
            return Ok(());
        };
        environment
            .install_documents(&catalogue.materialised(), &assignments.materialised())
            .map_err(EngineError::Store)
    }
}

/// The models this write would make unusable for something that runs on them: a persona's own
/// model must stay an enabled `chat` model, an enabled workflow version's decision model an
/// enabled `systemone` one. Keeping the alias is not enough: a model switched to another API, or
/// disabled, breaks its consumer as surely as a removal. A role is covered by the assignments
/// checks, which run before this one.
///
/// Only a model that is usable now and would stop being so is refused, so a consumer already
/// broken (its model removed by hand in the files) never blocks the save that repairs it.
fn broken_consumers(
    before: &Catalogue,
    after: &Catalogue,
    environment: &dyn AdminEnvironment,
    store: &crate::store::Store,
) -> Result<Vec<assistant_api::web::Diagnostic>, EngineError> {
    use assistant_core::admin::Api;
    let breaks =
        |alias: &str, api: Api| before.usable_as(alias, api) && !after.usable_as(alias, api);
    let mut errors = Vec::new();
    for persona in environment.persona_models() {
        if breaks(&persona.model, Api::Chat) {
            errors.push(diagnostic(
                "model_in_use",
                &format!("/models/{}", persona.model),
                format!(
                    "persona {} runs on {}, which must stay an enabled chat model: give the \
                     persona another model in its definition first",
                    persona.persona, persona.model
                ),
            ));
        }
    }
    for (workflow, alias) in store.workflows_needing_models()? {
        if breaks(&alias, Api::SystemOne) {
            errors.push(diagnostic(
                "model_in_use",
                &format!("/models/{alias}"),
                format!(
                    "workflow {workflow} names {alias} as its decision model, which must stay an \
                     enabled systemone model: propose a new version on another model first"
                ),
            ));
        }
    }
    errors.sort_by(|a, b| (&a.path, &a.message).cmp(&(&b.path, &b.message)));
    errors.dedup();
    Ok(errors)
}

/// The connections this write would let send a usable secret to an address it was not sent to
/// before: a stored key or a set environment variable, behind a connection whose address moves,
/// whose `api_key_env` now names another variable, or that is new. Each needs an explicit
/// confirmation; the path names the field that changed.
fn redirected_providers(
    before: &Catalogue,
    after: &Catalogue,
    environment: &dyn AdminEnvironment,
) -> Vec<(String, &'static str)> {
    after
        .providers
        .iter()
        .filter_map(|(name, provider)| {
            let changed = match before.providers.get(name) {
                None => "base_url",
                Some(previous) if previous.base_url != provider.base_url => "base_url",
                Some(previous) if previous.api_key_env != provider.api_key_env => "api_key_env",
                Some(_) => return None,
            };
            // A stored header can hold a secret as well as the key does, and it follows the address.
            let carries_header = changed == "base_url"
                && before
                    .providers
                    .get(name)
                    .and_then(|previous| previous.headers.as_ref())
                    .zip(provider.headers.as_ref())
                    .is_some_and(|(stored, kept)| {
                        kept.iter().any(|(header, value)| {
                            stored.iter().any(|(name, old)| {
                                name.eq_ignore_ascii_case(header) && old == value
                            })
                        })
                    });
            (carries_header
                || environment.credential(name, provider.api_key_env.as_deref())
                    != assistant_api::admin::CredentialState::Missing)
                .then(|| (name.clone(), changed))
        })
        .collect()
}

/// The aliases each role, persona and workflow names, for the `used_by` list of a model.
#[derive(Default)]
struct UsedAliases {
    by_alias: BTreeMap<String, Vec<String>>,
}

impl UsedAliases {
    fn collect(
        assignments: &Assignments,
        _catalogue: &Catalogue,
        personas: &[crate::ports::admin::PersonaModel],
    ) -> Self {
        let mut by_alias: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (role, assignment) in &assignments.agents {
            by_alias
                .entry(assignment.model.clone())
                .or_default()
                .push(format!("agents.{role}"));
        }
        for (layer, assignment) in &assignments.layers {
            by_alias
                .entry(assignment.model.clone())
                .or_default()
                .push(format!("layers.{layer}"));
        }
        if let Some(model) = &assignments.workflow_decision {
            by_alias
                .entry(model.clone())
                .or_default()
                .push("workflow_decision".to_owned());
        }
        for persona in personas {
            by_alias
                .entry(persona.model.clone())
                .or_default()
                .push(format!("persona {}", persona.persona));
        }
        Self { by_alias }
    }

    fn of(&self, alias: &str) -> Vec<String> {
        self.by_alias.get(alias).cloned().unwrap_or_default()
    }
}

fn providers(
    catalogue: &Catalogue,
    environment: Option<Arc<dyn AdminEnvironment>>,
) -> Vec<AdminProvider> {
    catalogue
        .providers
        .iter()
        .map(|(id, provider)| AdminProvider {
            id: id.clone(),
            label: provider.label.clone(),
            base_url: provider.base_url.clone(),
            api_key_env: provider.api_key_env.clone(),
            header_names: provider
                .headers
                .iter()
                .flatten()
                .map(|(name, _)| name.clone())
                .collect(),
            connect_timeout_ms: provider.connect_timeout_ms,
            request_timeout_ms: provider.request_timeout_ms,
            catalog_format: provider.catalog_format.map(|format| {
                match format {
                    assistant_core::admin::CatalogFormat::Omniroute => "omniroute",
                }
                .to_owned()
            }),
            proxy: provider.is_proxy(),
            enabled: provider.enabled,
            credential: environment
                .as_deref()
                .map(|environment| environment.credential(id, provider.api_key_env.as_deref()))
                .unwrap_or(assistant_api::admin::CredentialState::Missing)
                .as_str()
                .to_owned(),
            models: catalogue
                .models
                .iter()
                .filter(|model| &model.provider == id && model.enabled)
                .count() as u64,
        })
        .collect()
}

fn models_of(
    catalogue: &Catalogue,
    used: &UsedAliases,
    workflows: &BTreeMap<String, Vec<String>>,
    _environment: Option<&dyn AdminEnvironment>,
) -> Vec<AdminModel> {
    catalogue
        .models
        .iter()
        .map(|model| {
            let alias = model.alias();
            let mut users = used.of(&alias);
            users.extend(
                workflows
                    .get(&alias)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|workflow| format!("workflow {workflow}")),
            );
            AdminModel {
                capability_sources: serde_json::from_value(serde_json::json!(
                    model.capability_sources()
                ))
                .unwrap_or_default(),
                alias: alias.clone(),
                provider: model.provider.clone(),
                model: model.model.clone(),
                label: model.label.clone(),
                api: model.api.as_str().to_owned(),
                context_window: model.context_window,
                max_input_tokens: model.max_input_tokens,
                max_message_tokens: model.max_message_tokens,
                max_output_tokens: model.max_output_tokens,
                supports_tools: model.supports_tools.unwrap_or_default(),
                supports_parallel_tool_calls: model.supports_parallel_tool_calls,
                images: model.images,
                thinking: model.thinking.clone(),
                reasoning_history: (model.reasoning_history
                    != assistant_core::admin::ReasoningHistory::Preserve)
                    .then(|| model.reasoning_history.as_str().to_owned()),
                variants: model
                    .variants
                    .iter()
                    .flatten()
                    .map(|(name, body)| (name.clone(), Value::Object(body.clone())))
                    .collect(),
                default_variant: model.default_variant.clone(),
                enabled: model.enabled,
                provider_enabled: catalogue
                    .providers
                    .get(&model.provider)
                    .is_some_and(|provider| provider.enabled),
                used_by: users,
            }
        })
        .collect()
}

fn diagnostic(
    code: &'static str,
    path: &str,
    message: impl Into<String>,
) -> assistant_api::web::Diagnostic {
    assistant_api::web::Diagnostic {
        code: code.to_owned(),
        path: path.to_owned(),
        step_id: None,
        message: message.into(),
    }
}

fn unavailable() -> assistant_api::web::Diagnostic {
    diagnostic(
        "admin_unavailable",
        "",
        "this home has no administration environment; serve it with one to change providers",
    )
}

fn host_error(message: String) -> EngineError {
    EngineError::Invalid(vec![diagnostic("admin_host", "", message)])
}

#[cfg(test)]
mod tests;
