//! Administration: reading and rewriting the provider catalogue and the role assignments.
//!
//! The document is the owner's side of `config/models.json` and `config/config.json`. It lives in
//! the engine's `setting` table, under one revision shared with every other setting, and every
//! accepted write is materialised by the host into the two files the session runtime already
//! parses. The engine never reads a key and never contacts a provider: both go through
//! [`AdminEnvironment`], which the host implements.
//!
//! An accepted write is total: the caller sends the whole document, it is validated as a whole, and
//! it replaces the previous one. There is no merge, because a merge would let a stale screen
//! resurrect a provider the owner had removed in the meantime.

use std::collections::BTreeMap;
use std::sync::Arc;

use assistant_api::admin::{
    AdminAssignment, AdminChange, AdminConnectionTest, AdminDiscoveredModel, AdminDiscovery,
    AdminModel, AdminModelUsage, AdminProvider, AdminState,
};
use assistant_core::admin::{ASSIGNMENTS_KEY, Assignments, CATALOGUE_KEY, Catalogue, Checked};
use serde_json::Value;

use super::{Engine, EngineError};
use crate::ports::admin::AdminEnvironment;
use crate::store::settings::WriteResult;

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

/// What a key write came to.
#[derive(Clone, Debug, PartialEq)]
pub enum AdminKeyOutcome {
    /// Stored (or cleared): the new credential state, never the key.
    Stored {
        credential: String,
        replaced: bool,
    },
    Cleared,
    /// The connection does not exist, or has no key to clear.
    Missing,
    /// The host refused: its message names the path or the permission problem, never a secret.
    Failed(String),
    Unavailable,
}

impl Engine {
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
        let catalogue = match stored.catalogue.clone() {
            Some(document) => match Catalogue::check(document) {
                Checked::Ok(catalogue) => catalogue,
                // A stored document that no longer checks is shown as empty rather than hidden:
                // the owner can repair it from the screen, and nothing executes from it. The
                // diagnostics come from `admin_repair`, not from every read.
                Checked::Invalid(_) => Catalogue::default(),
            },
            None => Catalogue::default(),
        };
        let assignments = match stored.assignments.clone() {
            Some(document) => match Assignments::check(document) {
                Checked::Ok(assignments) => assignments,
                Checked::Invalid(_) => Assignments::default(),
            },
            None => Assignments::default(),
        };
        let environment = self.admin();
        // A home holding no document yet has nothing the files could disagree with: the files are
        // the runtime's own until the first accepted write replaces them.
        let files_in_sync = stored.catalogue.is_none()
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
            at: crate::store::views::instant_text(change.at_ms),
            actor: change.actor,
        });
        Ok(AdminState {
            revision: stored.revision,
            providers: providers(&catalogue, environment.clone()),
            models: models_of(&catalogue, &used, &models, environment.as_deref()),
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
        })
    }

    /// Replace the catalogue document at `expected`. The host re-parses the materialised bytes with
    /// the runtime's own parser before they are written, so a catalogue the runtime would refuse is
    /// never installed; when that happens its message is returned as a single refusal.
    pub async fn write_catalogue(
        &self,
        expected: u64,
        document: Value,
        confirm_redirect: bool,
    ) -> Result<AdminWrite, EngineError> {
        let Some(environment) = self.admin() else {
            return Ok(AdminWrite::Unavailable);
        };
        let catalogue = match Catalogue::check(document) {
            Checked::Ok(catalogue) => catalogue,
            Checked::Invalid(errors) => return Ok(AdminWrite::Refused(errors)),
        };
        // Assignments first: a catalogue that drops a model a role still names would leave the
        // stored pair inconsistent, and the runtime without a model for that role.
        let stored = self.store.read_admin()?;
        // A stored catalogue that no longer checks is repaired from the screen, never merged into a
        // write: its provider list is what the redirection check reads, and an empty stand-in would
        // silently lose that protection.
        let stored_catalogue = match stored.catalogue.clone() {
            Some(document) => match Catalogue::check(document) {
                Checked::Ok(catalogue) => catalogue,
                Checked::Invalid(errors) => return Ok(AdminWrite::Refused(errors)),
            },
            None => Catalogue::default(),
        };
        // A connection whose `headers` the document omits keeps the ones already stored: the screen
        // shows header names but never their values, so it cannot send them back, and a save must
        // not drop a header the owner set by hand.
        let catalogue = catalogue.with_kept_headers(&stored_catalogue);
        let errors = catalogue.validate();
        if !errors.is_empty() {
            return Ok(AdminWrite::Refused(errors));
        }
        let assignments = match stored.assignments {
            Some(document) => match Assignments::check(document) {
                Checked::Ok(assignments) => assignments,
                Checked::Invalid(errors) => return Ok(AdminWrite::Refused(errors)),
            },
            None => Assignments::default(),
        };
        let broken = assignments.validate_against(&catalogue);
        if !broken.is_empty() {
            return Ok(AdminWrite::Refused(broken));
        }
        // A model a persona or an approved workflow names cannot vanish either: that would leave a
        // persona unable to start, or a workflow whose decision model no longer resolves.
        let removed = removed_aliases(
            &stored_catalogue,
            &catalogue,
            environment.as_ref(),
            &self.store,
        )?;
        if !removed.is_empty() {
            return Ok(AdminWrite::Refused(removed));
        }
        let redirected = redirected_providers(&stored_catalogue, &catalogue, environment.as_ref());
        if !redirected.is_empty() && !confirm_redirect {
            return Ok(AdminWrite::Refused(
                redirected
                    .into_iter()
                    .map(|provider| {
                        diagnostic(
                            "redirect_unconfirmed",
                            &format!("/providers/{provider}/base_url"),
                            format!(
                                "a key is already stored for {provider} at another address;                                  confirm that this connection may point at the new one"
                            ),
                        )
                    })
                    .collect(),
            ));
        }
        self.commit(
            expected,
            catalogue,
            assignments,
            environment.as_ref(),
            false,
        )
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
        let stored = self.store.read_admin()?;
        let catalogue = match stored.catalogue {
            Some(document) => match Catalogue::check(document) {
                Checked::Ok(catalogue) => catalogue,
                Checked::Invalid(errors) => return Ok(AdminWrite::Refused(errors)),
            },
            None => Catalogue::default(),
        };
        let errors = assignments.validate_against(&catalogue);
        if !errors.is_empty() {
            return Ok(AdminWrite::Refused(errors));
        }
        self.commit(
            expected,
            catalogue,
            assignments,
            environment.as_ref(),
            false,
        )
        .await
    }

    /// Import the files already on disk as the first revision, once. A home whose documents exist
    /// only as files keeps every customisation, and the next edit goes through the screen; a home
    /// already holding the document is left untouched.
    pub async fn import_admin_documents(&self) -> Result<ImportOutcome, EngineError> {
        let Some(environment) = self.admin() else {
            return Ok(ImportOutcome::Unavailable);
        };
        let stored = self.store.read_admin()?;
        if stored.catalogue.is_some() {
            return Ok(ImportOutcome::AlreadyHeld);
        }
        let documents = environment.read_documents().unwrap_or_default();
        // The files are in the runtime's shape, not the document's: they are converted first, so a
        // home configured by hand keeps every connection and every alias it already had.
        let catalogue = documents
            .catalogue
            .as_deref()
            .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
            .and_then(|document| match Catalogue::from_runtime_file(document) {
                Checked::Ok(catalogue) if catalogue.validate().is_empty() => Some(catalogue),
                _ => None,
            });
        let Some(catalogue) = catalogue else {
            // Nothing usable to import: the screen starts from an empty document the owner fills,
            // and the files are left exactly as they are.
            return Ok(ImportOutcome::NothingToImport);
        };
        // A file that holds roles must convert, or the import stops: adopting an empty document in
        // its place would silently overwrite every role the owner had assigned.
        let assignments = match documents.assignments.as_deref() {
            None => Assignments::default(),
            Some(bytes) => {
                let converted = serde_json::from_slice::<Value>(bytes)
                    .ok()
                    .and_then(|document| match Assignments::from_runtime_file(document) {
                        Checked::Ok(assignments)
                            if assignments.validate_against(&catalogue).is_empty() =>
                        {
                            Some(assignments)
                        }
                        _ => None,
                    });
                match converted {
                    Some(assignments) => assignments,
                    None => return Ok(ImportOutcome::NothingToImport),
                }
            }
        };
        match self
            .commit(
                stored.revision,
                catalogue,
                assignments,
                environment.as_ref(),
                true,
            )
            .await?
        {
            AdminWrite::Applied(state) => Ok(ImportOutcome::Imported(state.revision)),
            AdminWrite::Stale(_) => Ok(ImportOutcome::AlreadyHeld),
            AdminWrite::Refused(_) => Ok(ImportOutcome::NothingToImport),
            AdminWrite::Unavailable => Ok(ImportOutcome::Unavailable),
        }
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
        let stored = self.store.read_admin()?;
        let catalogue = stored
            .catalogue
            .clone()
            .and_then(|document| serde_json::from_value::<Catalogue>(document).ok())
            .unwrap_or_default();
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

    /// Remove one connection's stored key. The environment variable it may name keeps working.
    pub fn clear_admin_key(&self, provider: &str) -> Result<AdminKeyOutcome, EngineError> {
        let Some(environment) = self.admin() else {
            return Ok(AdminKeyOutcome::Unavailable);
        };
        match environment.clear_key(provider) {
            Ok(true) => Ok(AdminKeyOutcome::Cleared),
            Ok(false) => Ok(AdminKeyOutcome::Missing),
            Err(error) => Ok(AdminKeyOutcome::Failed(error)),
        }
    }

    /// What one connection announces, without changing anything.
    pub async fn discover_models(&self, provider: &str) -> Result<AdminDiscovery, EngineError> {
        let Some(environment) = self.admin() else {
            return Err(EngineError::Invalid(vec![unavailable()]));
        };
        let stored = self.store.read_admin()?;
        let catalogue = stored
            .catalogue
            .clone()
            .and_then(|document| serde_json::from_value::<Catalogue>(document).ok())
            .unwrap_or_default();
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
        let models = announced
            .into_iter()
            .map(|model| AdminDiscoveredModel {
                declared: declared.contains(&format!("{provider}/{}", model.id)),
                id: model.id,
                context_window: model.context_window,
                max_output_tokens: model.max_output_tokens,
                supports_tools: model.supports_tools,
                effort_tiers: model.effort_tiers,
            })
            .collect();
        Ok(AdminDiscovery {
            provider: provider.to_owned(),
            ok: true,
            status: None,
            error: None,
            models,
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
        let stored = self.store.read_admin()?;
        let catalogue = stored
            .catalogue
            .clone()
            .and_then(|document| serde_json::from_value::<Catalogue>(document).ok())
            .unwrap_or_default();
        let Some(entry) = catalogue.providers.get(provider).cloned() else {
            return Err(EngineError::Invalid(vec![diagnostic(
                "unknown_provider",
                "/provider",
                format!("no connection {provider}"),
            )]));
        };
        Ok(environment.test_connection(provider, &entry).await)
    }

    /// Everything that would break if `alias` were removed: the roles, personas and workflows that
    /// name it right now. Asked before a removal, so an administrative edit never silently
    /// invalidates an approved workflow.
    pub fn admin_model_usage(&self, alias: &str) -> Result<AdminModelUsage, EngineError> {
        let stored = self.store.read_admin()?;
        let assignments = stored
            .assignments
            .clone()
            .and_then(|document| serde_json::from_value::<Assignments>(document).ok())
            .unwrap_or_default();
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

    /// Commit one accepted pair: materialise, then store. The files are written before the
    /// revision advances, so a failed write leaves the stored document exactly as it was.
    async fn commit(
        &self,
        expected: u64,
        catalogue: Catalogue,
        assignments: Assignments,
        environment: &dyn AdminEnvironment,
        seed: bool,
    ) -> Result<AdminWrite, EngineError> {
        let catalogue_document = serde_json::to_value(&catalogue)
            .map_err(|error| EngineError::Store(error.to_string()))?;
        let assignments_document = serde_json::to_value(&assignments)
            .map_err(|error| EngineError::Store(error.to_string()))?;
        // A revision that moved is refused before anything is materialised: a stale screen must not
        // leave the files holding a document the database never accepted.
        if self.store.read_admin()?.revision != expected {
            return Ok(AdminWrite::Stale(Box::new(self.admin_state()?)));
        }
        // The files are only rewritten when they say something else: adopting a home that is
        // already exactly as the document describes it must not touch them.
        if !environment.documents_match(&catalogue.materialised(), &assignments.materialised()) {
            match environment
                .write_documents(&catalogue.materialised(), &assignments.materialised())
            {
                Ok((_, _)) => {}
                Err(error) => return Ok(AdminWrite::Refused(vec![diagnostic("files", "", error)])),
            }
        }
        let mut documents = BTreeMap::new();
        documents.insert(CATALOGUE_KEY, catalogue_document);
        documents.insert(ASSIGNMENTS_KEY, assignments_document);
        let now = self.now_ms();
        let outcome = self
            .store
            .write_admin(expected, documents, "owner".into(), now, seed)
            .await?;
        match outcome {
            WriteResult::Applied(_) => Ok(AdminWrite::Applied(Box::new(self.admin_state()?))),
            WriteResult::Stale => {
                // A concurrent write won between the check and the commit: put the files back to
                // what the database holds, so the two never disagree.
                self.rematerialise(environment)?;
                Ok(AdminWrite::Stale(Box::new(self.admin_state()?)))
            }
            WriteResult::Invalid => Ok(AdminWrite::Refused(vec![diagnostic(
                "admin_invalid",
                "",
                "the documents could not be stored",
            )])),
        }
    }
}

impl Engine {
    /// Rewrite the runtime's files from the stored documents, after a write lost its revision.
    ///
    /// Only from documents that read back whole: writing a stand-in for a stored document that no
    /// longer parses would replace the owner's configuration with nothing, which is worse than the
    /// divergence the screen already reports. When that happens the files are left as they are and
    /// the next accepted write repairs them.
    fn rematerialise(&self, environment: &dyn AdminEnvironment) -> Result<(), EngineError> {
        let stored = self.store.read_admin()?;
        let Some(catalogue) = stored
            .catalogue
            .and_then(|document| Catalogue::check(document).accepted())
        else {
            return Ok(());
        };
        let Some(assignments) = stored
            .assignments
            .and_then(|document| Assignments::check(document).accepted())
        else {
            return Ok(());
        };
        environment
            .write_documents(&catalogue.materialised(), &assignments.materialised())
            .map(|_| ())
            .map_err(EngineError::Store)
    }
}

/// The aliases this write would remove or disable while something still runs on them: a persona's
/// own model, or the decision model of an enabled workflow version. A role is covered by the
/// assignments check, which runs before this one.
fn removed_aliases(
    before: &Catalogue,
    after: &Catalogue,
    environment: &dyn AdminEnvironment,
    store: &crate::store::Store,
) -> Result<Vec<assistant_api::web::Diagnostic>, EngineError> {
    let remaining = after.enabled_aliases();
    let mut gone: Vec<String> = before
        .enabled_aliases()
        .into_iter()
        .filter(|alias| !remaining.contains(alias))
        .collect();
    gone.sort();
    if gone.is_empty() {
        return Ok(Vec::new());
    }
    let personas = environment.persona_models();
    let workflows = store.workflows_needing_models()?;
    let mut errors = Vec::new();
    for alias in gone {
        for persona in personas.iter().filter(|persona| persona.model == alias) {
            errors.push(diagnostic(
                "model_in_use",
                &format!("/models/{alias}"),
                format!(
                    "persona {} runs on {alias}: give it another model in its definition first",
                    persona.persona
                ),
            ));
        }
        for (workflow, _) in workflows.iter().filter(|(_, needed)| *needed == alias) {
            errors.push(diagnostic(
                "model_in_use",
                &format!("/models/{alias}"),
                format!(
                    "workflow {workflow} names {alias} as its decision model: propose a new version                      on another model first"
                ),
            ));
        }
    }
    Ok(errors)
}

/// The connections whose key is stored and whose base URL the write would change: the one edit that
/// could send an existing secret somewhere else, so it asks for an explicit confirmation.
fn redirected_providers(
    before: &Catalogue,
    after: &Catalogue,
    environment: &dyn AdminEnvironment,
) -> Vec<String> {
    after
        .providers
        .iter()
        .filter(|(name, provider)| {
            before
                .providers
                .get(*name)
                .is_some_and(|previous| previous.base_url != provider.base_url)
                && environment.credential(name, provider.api_key_env.as_deref())
                    == assistant_api::admin::CredentialState::Stored
        })
        .map(|(name, _)| name.clone())
        .collect()
}

/// What the first import did.
#[derive(Clone, Debug, PartialEq)]
pub enum ImportOutcome {
    /// The files were adopted as the first revision.
    Imported(u64),
    /// A catalogue document is already stored: nothing to do.
    AlreadyHeld,
    /// No usable catalogue on disk: the screen starts empty and the files are untouched.
    NothingToImport,
    Unavailable,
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
                alias: alias.clone(),
                provider: model.provider.clone(),
                model: model.model.clone(),
                label: model.label.clone(),
                api: model.api.as_str().to_owned(),
                context_window: model.context_window,
                max_input_tokens: model.max_input_tokens,
                max_message_tokens: model.max_message_tokens,
                max_output_tokens: model.max_output_tokens,
                supports_tools: model.supports_tools,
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
