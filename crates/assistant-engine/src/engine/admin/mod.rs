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

use assistant_core::time::instant;
use std::collections::BTreeMap;
use std::sync::Arc;

use assistant_api::admin::{
    AdminAssignment, AdminChange, AdminConnectionTest, AdminDiscoveredModel, AdminDiscovery,
    AdminModel, AdminModelUsage, AdminProvider, AdminState,
};
use assistant_core::admin::{ASSIGNMENTS_KEY, Assignments, CATALOGUE_KEY, Catalogue, Checked};
use serde_json::Value;

use super::{Engine, EngineError};
use crate::ports::admin::{AdminEnvironment, PersonaEditBatch, PersonaEdits};
use crate::store::settings::WriteResult;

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

/// The consents a catalogue write carries, each for one edit the engine never makes on its own.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CatalogueConsent {
    /// A connection with a usable credential may point at another address, or name another
    /// environment variable: the edits that could send an existing secret somewhere else.
    pub redirect: bool,
    /// The runtime files a home could not import may be replaced by this document.
    pub replace_unimported: bool,
}

impl CatalogueConsent {
    /// Only the redirection is consented to.
    pub const REDIRECT: Self = Self {
        redirect: true,
        replace_unimported: false,
    };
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
            .and_then(|stored| stored.assignments)
            .and_then(|document| Assignments::check(document).accepted())
            .and_then(|assignments| assignments.workflow_decision)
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
        let import_problem = match (&stored.catalogue, environment.as_deref()) {
            (None, Some(environment)) => match importable(environment) {
                Importable::Problem(problem) => Some(problem),
                Importable::Nothing | Importable::Ready(..) => None,
            },
            _ => None,
        };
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
            import_problem,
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
        let removed = broken_consumers(
            &stored_catalogue,
            &catalogue,
            environment.as_ref(),
            &self.store,
        )?;
        if !removed.is_empty() {
            return Ok(AdminWrite::Refused(removed));
        }
        // A home whose files could not be imported holds a configuration the screen never showed:
        // replacing it is the owner's decision, made knowing the reason.
        if stored.catalogue.is_none()
            && !consent.replace_unimported
            && let Importable::Problem(problem) = importable(environment.as_ref())
        {
            return Ok(AdminWrite::Refused(vec![diagnostic(
                "import_unconfirmed",
                "",
                format!(
                    "the existing model files could not be imported ({problem}); confirm that this \
                     catalogue may replace them"
                ),
            )]));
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
        self.commit(
            expected,
            catalogue,
            assignments,
            environment.as_ref(),
            false,
            None,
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
        let stored_catalogue_missing = stored.catalogue.is_none();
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
        // Saving the assignments also materialises the catalogue: over files the first import could
        // not adopt, that would replace them without the consent a catalogue save asks for.
        if stored_catalogue_missing
            && let Importable::Problem(problem) = importable(environment.as_ref())
        {
            return Ok(AdminWrite::Refused(vec![diagnostic(
                "import_unconfirmed",
                "",
                format!(
                    "the existing model files could not be imported ({problem}); save the catalogue \
                     first, confirming that it may replace them"
                ),
            )]));
        }
        self.commit(
            expected,
            catalogue,
            assignments,
            environment.as_ref(),
            false,
            None,
        )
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
            let Some(Checked::Ok(mut assignments)) = stored.assignments.map(Assignments::check)
            else {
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

    /// Import the files already on disk as the first revision, once. A home whose documents exist
    /// only as files keeps every customisation, and the next edit goes through the screen; a home
    /// already holding the document is left untouched.
    pub async fn import_admin_documents(&self) -> Result<ImportOutcome, EngineError> {
        let Some(environment) = self.admin() else {
            return Ok(ImportOutcome::Unavailable);
        };
        self.recover_interrupted_save(environment.as_ref())?;
        let stored = self.store.read_admin()?;
        if stored.catalogue.is_some() {
            return Ok(ImportOutcome::AlreadyHeld);
        }
        let (catalogue, assignments) = match importable(environment.as_ref()) {
            Importable::Nothing => return Ok(ImportOutcome::NothingToImport),
            Importable::Problem(problem) => return Ok(ImportOutcome::NotImportable(problem)),
            Importable::Ready(catalogue, assignments) => (catalogue, assignments),
        };
        match self
            .commit(
                stored.revision,
                catalogue,
                assignments,
                environment.as_ref(),
                true,
                None,
            )
            .await?
        {
            AdminWrite::Applied(state) => Ok(ImportOutcome::Imported(state.revision)),
            AdminWrite::Stale(_) => Ok(ImportOutcome::AlreadyHeld),
            AdminWrite::Refused(errors) => Ok(ImportOutcome::NotImportable(
                errors
                    .into_iter()
                    .map(|error| error.message)
                    .collect::<Vec<_>>()
                    .join("; "),
            )),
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

    /// Validate the owner's replacement choice and report where the source model is used.
    pub fn preview_model_replacement(
        &self,
        from: &str,
        to: &str,
        variant: Option<&str>,
    ) -> Result<ReplacementPreview, EngineError> {
        let stored = self.store.read_admin()?;
        let catalogue = stored
            .catalogue
            .and_then(|document| Catalogue::check(document).accepted())
            .unwrap_or_default();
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
        let mut assignments = stored
            .assignments
            .and_then(|document| Assignments::check(document).accepted())
            .unwrap_or_default();
        for assignment in assignments
            .agents
            .values_mut()
            .chain(assignments.layers.values_mut())
        {
            if assignment.model == from {
                assignment.model = to.to_owned();
                assignment.variant = variant.map(str::to_owned);
            }
        }
        if assignments.workflow_decision.as_deref() == Some(from) {
            assignments.workflow_decision = Some(to.to_owned());
        }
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
        usage.workflows.dedup();
        Ok(ReplacementPreview { usage, not_changed })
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

    /// Commit one accepted pair: check it with the runtime's rules, install the files, then store.
    ///
    /// The whole save runs under one lock, so two saves never interleave between the files and the
    /// database. The files are installed before the revision advances, and put back whenever the
    /// database does not take the documents (a lost revision, a refusal, a store error), so the
    /// files never hold a configuration the database did not accept. A crash between the two is
    /// repaired at the next start from the journal the host keeps for that window.
    async fn commit(
        &self,
        expected: u64,
        catalogue: Catalogue,
        assignments: Assignments,
        environment: &dyn AdminEnvironment,
        seed: bool,
        personas: Option<Box<dyn PersonaEditBatch + '_>>,
    ) -> Result<AdminWrite, EngineError> {
        let _save = self.admin_saves.lock().await;
        let catalogue_document = serde_json::to_value(&catalogue)
            .map_err(|error| EngineError::Store(error.to_string()))?;
        let assignments_document = serde_json::to_value(&assignments)
            .map_err(|error| EngineError::Store(error.to_string()))?;
        let materialised = (catalogue.materialised(), assignments.materialised());
        // Checked even when the files already say the same thing: matching files prove only that
        // the two shapes agree, not that the runtime can run on them.
        if let Err(error) = environment.validate_documents(&materialised.0, &materialised.1) {
            return Ok(AdminWrite::Refused(vec![diagnostic(
                "runtime_refused",
                "",
                error,
            )]));
        }
        // Files an earlier save left unrepaired are repaired from the database first: installing
        // over them would make their journal describe the wrong files.
        if environment.interrupted_save().is_some()
            && let Err(error) = self.recover_interrupted_save(environment)
        {
            return Ok(AdminWrite::Refused(vec![diagnostic(
                "files",
                "",
                format!(
                    "an earlier save left the files unrepaired and they cannot be repaired now: {error}"
                ),
            )]));
        }
        // A revision that moved is refused before anything is materialised: a stale screen must not
        // leave the files holding a document the database never accepted.
        if self.store.read_admin()?.revision != expected {
            return Ok(AdminWrite::Stale(Box::new(self.admin_state()?)));
        }
        // The files are only rewritten when they say something else: adopting a home that is
        // already exactly as the document describes it must not touch them.
        let previous = if let Some(batch) =
            personas.as_ref().filter(|batch| !batch.files().is_empty())
        {
            match environment.install_replacement(
                &materialised.0,
                &materialised.1,
                expected,
                batch.files(),
            ) {
                Ok(previous) => Some(previous),
                Err(error) => return Ok(AdminWrite::Refused(vec![diagnostic("files", "", error)])),
            }
        } else if environment.documents_match(&materialised.0, &materialised.1) {
            None
        } else {
            match environment.install_documents(&materialised.0, &materialised.1) {
                Ok(previous) => Some(previous),
                Err(error) => return Ok(AdminWrite::Refused(vec![diagnostic("files", "", error)])),
            }
        };
        let mut documents = BTreeMap::new();
        documents.insert(CATALOGUE_KEY, catalogue_document);
        documents.insert(ASSIGNMENTS_KEY, assignments_document);
        let now = self.now_ms();
        let outcome = self
            .store
            .write_admin(expected, documents, "owner".into(), now, seed)
            .await;
        if !matches!(outcome, Ok(WriteResult::Applied(_)))
            && let Some(previous) = &previous
            && let Err(error) = environment
                .repair_persona_edits(false)
                .and_then(|()| environment.restore_documents(previous))
        {
            // The journal stays: the next start puts the files back to what the database holds.
            tracing::error!(%error, "an administrative save was not stored and its files could not be put back");
            return Err(EngineError::Store(error));
        }
        if previous.is_some() {
            environment.settle_documents();
        }
        if matches!(outcome, Ok(WriteResult::Applied(_)))
            && let Some(batch) = personas
        {
            batch.publish();
        }
        match outcome? {
            WriteResult::Applied(_) => Ok(AdminWrite::Applied(Box::new(self.admin_state()?))),
            WriteResult::Stale => Ok(AdminWrite::Stale(Box::new(self.admin_state()?))),
            WriteResult::Invalid => Ok(AdminWrite::Refused(vec![diagnostic(
                "admin_invalid",
                "",
                "the documents could not be stored",
            )])),
        }
    }
}

impl Engine {
    /// Repair the files after a save that was interrupted between their installation and the
    /// database commit: the database decides. When it holds a document the files are rewritten
    /// from it (the interrupted save is in it or not, and either way the files now agree); when it
    /// holds none (an interrupted first import) the files go back to what they were before.
    ///
    /// Only from documents that read back whole: writing a stand-in for a stored document that no
    /// longer parses would replace the owner's configuration with nothing. In that case the files
    /// are put back to their previous bytes instead, and the screen reports what it cannot read.
    /// Repair a journal before the host starts reading the saved runtime and persona files.
    pub fn recover_admin_files(
        &self,
        environment: &dyn AdminEnvironment,
    ) -> Result<(), EngineError> {
        self.recover_interrupted_save(environment)
    }

    fn recover_interrupted_save(
        &self,
        environment: &dyn AdminEnvironment,
    ) -> Result<(), EngineError> {
        // A journal that cannot be read is not repaired here: it may hold the only copy of the
        // files from before an interrupted save, so it is kept for the owner and the start goes
        // on, as it did before replacements were journaled.
        let replacement = environment
            .replacement_journal_revision()
            .inspect_err(|error| {
                tracing::error!(%error, "the administration save journal cannot be read");
            })
            .ok()
            .flatten();
        if let Some(expected) = replacement {
            let committed = self
                .store
                .last_admin_change()?
                .is_some_and(|change| change.revision > expected);
            environment
                .repair_persona_edits(committed)
                .map_err(EngineError::Store)?;
            if !committed && let Some(previous) = environment.interrupted_save() {
                environment
                    .restore_documents(&previous)
                    .map_err(EngineError::Store)?;
                environment.settle_documents();
                return Ok(());
            }
        }
        let Some(previous) = environment.interrupted_save() else {
            return Ok(());
        };
        let stored = self.store.read_admin()?;
        let documents = stored
            .catalogue
            .and_then(|document| Catalogue::check(document).accepted())
            .zip(
                stored
                    .assignments
                    .and_then(|document| Assignments::check(document).accepted()),
            );
        let repaired = match documents {
            Some((catalogue, assignments)) => environment
                .install_documents(&catalogue.materialised(), &assignments.materialised())
                .map(|_| ()),
            None => environment.restore_documents(&previous),
        };
        repaired.map_err(EngineError::Store)?;
        environment.settle_documents();
        Ok(())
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

/// What the first import did.
#[derive(Clone, Debug, PartialEq)]
pub enum ImportOutcome {
    /// The files were adopted as the first revision.
    Imported(u64),
    /// A catalogue document is already stored: nothing to do.
    AlreadyHeld,
    /// No catalogue on disk: the screen starts empty and the files are untouched.
    NothingToImport,
    /// The files exist but cannot be adopted as they are: the message says why. They are left
    /// untouched, the screen shows the message, and a save that would replace them needs the
    /// owner's confirmation.
    NotImportable(String),
    Unavailable,
}

/// What the runtime files of a home that holds no document yet come to.
enum Importable {
    /// No `models.json`.
    Nothing,
    /// Both files convert and pass the runtime's own checks.
    Ready(Catalogue, Assignments),
    /// The files are there but would not survive a conversion: why, for the operator.
    Problem(String),
}

/// Convert the runtime files to documents. The files are in the runtime's shape, not the
/// document's: converted first, so a home configured by hand keeps every connection and alias it
/// already had. A file that holds roles must convert too, or the import stops: adopting an empty
/// document in its place would silently overwrite every role the owner had assigned.
fn importable(environment: &dyn AdminEnvironment) -> Importable {
    let documents = match environment.read_documents() {
        Ok(documents) => documents,
        Err(error) => return Importable::Problem(error),
    };
    let Some(bytes) = documents.catalogue else {
        return Importable::Nothing;
    };
    let messages = |errors: Vec<assistant_api::web::Diagnostic>| {
        errors
            .into_iter()
            .map(|error| {
                format!("{} {}", error.path, error.message)
                    .trim()
                    .to_owned()
            })
            .collect::<Vec<_>>()
            .join("; ")
    };
    let catalogue = match serde_json::from_slice::<Value>(&bytes) {
        Err(error) => return Importable::Problem(format!("models.json is not JSON: {error}")),
        Ok(document) => match Catalogue::from_runtime_file(document) {
            Checked::Invalid(errors) => {
                return Importable::Problem(format!("models.json: {}", messages(errors)));
            }
            Checked::Ok(catalogue) => catalogue,
        },
    };
    let errors = catalogue.validate();
    if !errors.is_empty() {
        return Importable::Problem(format!("models.json: {}", messages(errors)));
    }
    let assignments = match documents.assignments {
        None => Assignments::default(),
        Some(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Err(error) => return Importable::Problem(format!("config.json is not JSON: {error}")),
            Ok(document) => match Assignments::from_runtime_file(document) {
                Checked::Invalid(errors) => {
                    return Importable::Problem(format!("config.json: {}", messages(errors)));
                }
                Checked::Ok(assignments) => assignments,
            },
        },
    };
    let errors = assignments.validate_against(&catalogue);
    if !errors.is_empty() {
        return Importable::Problem(format!("config.json: {}", messages(errors)));
    }
    if let Err(error) =
        environment.validate_documents(&catalogue.materialised(), &assignments.materialised())
    {
        return Importable::Problem(error);
    }
    Importable::Ready(catalogue, assignments)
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
