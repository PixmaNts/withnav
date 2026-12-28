//! Administration of the models: the provider catalogue, the role assignments, their keys and the
//! probes of a connection. The files the session runtime reads are the documents; nothing else
//! holds them. A write names the revision of what was read, so a change made elsewhere meanwhile
//! is told instead of overwritten.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Weak};

use bosco_core::admin::{Assignments, Catalogue};
use bosco_core::api::admin::{AdminModelUsage, AdminState, CredentialState};
use bosco_core::api::web::Diagnostic;
use bosco_core::definitions::DEFAULT_DECISION_MODEL;
use bosco_core::time::instant;
use bosco_engine::{Engine, EngineError};
use withnav_harness::provider::auth;
use withnav_harness::provider::error::ProviderError;
use withnav_harness::provider::openai::ClientCache;
use withnav_harness::session::store::HistoryStore;

use crate::BoscoDirs;
use crate::persona_editor::{ModelBatch, PersonaEditor, PersonaEdits};
use crate::persona_host::HostCore;
use crate::personas::{Persona, Roster};

mod files;
mod models_dev;
mod probe;
mod replacement;
mod runtime;
mod uses;

pub(crate) use files::workflow_decision;
pub(crate) use models_dev::suggest_capabilities;
pub use replacement::Replaced;

use files::Documents;

/// Why an administration operation did not happen.
#[derive(Debug)]
pub enum AdminError {
    /// The documents moved since the caller read them: nothing was written.
    Stale,
    /// Refused before anything was written, one diagnostic per problem at its pointer.
    Refused(Vec<Diagnostic>),
    /// The write would send a secret somewhere new and was not confirmed.
    Unconfirmed(Vec<Diagnostic>),
    /// What a replacement changed has been changed again: it is not undone.
    Moved(Vec<Diagnostic>),
    /// No such connection, key or replacement.
    Missing,
    /// The stored key is not the one the caller wanted to clear: it was left.
    KeyChanged,
    KeyRefused(String),
    /// The connection did not give its list of models.
    Unreachable(String),
    /// A file of the documents cannot be read or understood; the message names it.
    Unreadable(String),
    /// The host's files or engine failed; the message never holds a secret.
    Failed(String),
}

impl From<String> for AdminError {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

impl From<EngineError> for AdminError {
    fn from(error: EngineError) -> Self {
        match error {
            EngineError::Invalid(errors) => Self::Refused(errors),
            other => Self::Failed(other.to_string()),
        }
    }
}

fn refuse(errors: Vec<Diagnostic>) -> Result<(), AdminError> {
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AdminError::Refused(errors))
    }
}

pub struct HostAdmin {
    engine: Engine,
    dirs: BoscoDirs,
    /// The personas served, when the host has conversations.
    core: Option<Weak<HostCore>>,
    clients: ClientCache,
    /// Held around each change of the stored keys: it reads the whole file, then replaces it.
    keys: std::sync::Mutex<()>,
    /// The replacements that can still be undone; held across each replacement and undo.
    undos: tokio::sync::Mutex<BTreeMap<String, replacement::Undo>>,
}

impl HostAdmin {
    pub fn new(engine: Engine, dirs: BoscoDirs) -> Self {
        Self {
            engine,
            dirs,
            core: None,
            clients: ClientCache::new(),
            keys: Default::default(),
            undos: Default::default(),
        }
    }

    /// The administration of the models of a host that serves conversations.
    pub(crate) fn over(core: &Arc<HostCore>) -> Arc<Self> {
        let mut admin = Self::new(core.engine.clone(), core.dirs.clone());
        admin.core = Some(Arc::downgrade(core));
        Arc::new(admin)
    }

    pub fn state(&self) -> Result<AdminState, AdminError> {
        let documents = self.read()?;
        let revision = documents.revision();
        let Documents {
            mut catalogue,
            assignments,
        } = documents;
        let credentials = catalogue
            .providers
            .iter()
            .map(|(id, provider)| {
                let credential = self.credential(id, provider.api_key_env.as_deref());
                (id.clone(), credential)
            })
            .collect();
        let seen = self.seen();
        let gone = catalogue
            .models
            .iter()
            .filter(|model| {
                let seen = seen.get(&model.provider);
                seen.is_some_and(|seen| seen.lost.contains(&model.model))
            })
            .map(bosco_core::admin::Model::alias)
            .collect();
        catalogue.redact_headers();
        let used_by = self.uses(&assignments)?.by_alias();
        Ok(AdminState {
            revision,
            catalogue,
            assignments,
            credentials,
            used_by,
            gone,
            workflow_decision_default: DEFAULT_DECISION_MODEL.to_owned(),
            changed_at: self.changed_at(),
        })
    }

    /// Replaces the catalogue at `revision`. `confirm_redirect` is the owner's consent to send a
    /// usable secret somewhere it was not sent.
    pub fn write_catalogue(
        &self,
        revision: &str,
        mut catalogue: Catalogue,
        confirm_redirect: bool,
    ) -> Result<AdminState, AdminError> {
        self.edit(Some(revision), |documents| {
            let stored = &documents.catalogue;
            catalogue.keep_headers(stored);
            refuse(catalogue.validate())?;
            refuse(documents.assignments.validate_against(&catalogue))?;
            let uses = self.uses(&documents.assignments)?;
            refuse(uses.broken_by(stored, &catalogue))?;
            let redirected = self.redirected(stored, &catalogue);
            if !confirm_redirect && !redirected.is_empty() {
                return Err(AdminError::Unconfirmed(redirected));
            }
            documents.catalogue = catalogue;
            Ok(())
        })?;
        self.state()
    }

    /// Replaces the role assignments at `revision`.
    pub fn write_assignments(
        &self,
        revision: &str,
        assignments: Assignments,
    ) -> Result<AdminState, AdminError> {
        self.edit(Some(revision), |documents| {
            refuse(assignments.validate_against(&documents.catalogue))?;
            documents.assignments = assignments;
            Ok(())
        })?;
        self.state()
    }

    /// Takes the model assigned to `role` out of the assignments, when they name one.
    pub(crate) fn unassign(&self, role: &str) -> Result<(), String> {
        let unassigned = self.read().and_then(|documents| {
            if !documents.assignments.agents.contains_key(role) {
                return Ok(());
            }
            self.edit(None, |documents| {
                documents.assignments.agents.remove(role);
                Ok(())
            })
        });
        unassigned.map_err(|error| match error {
            AdminError::Refused(errors) => {
                let reasons: Vec<_> = errors.into_iter().map(|e| e.message).collect();
                reasons.join("; ")
            }
            AdminError::Failed(message) | AdminError::Unreadable(message) => message,
            other => format!("{other:?}"),
        })
    }

    /// Stores one connection's key, never read back; returns whether it replaced one. Moving a
    /// stored key to another address is consented to where that address changes, never here.
    pub fn store_key(&self, provider: &str, key: &str) -> Result<bool, AdminError> {
        // A key stored for an undeclared name would be a secret nothing uses.
        if !self.read()?.catalogue.providers.contains_key(provider) || key.trim().is_empty() {
            return Err(AdminError::Missing);
        }
        if key.len() > 4_096 || key.chars().any(char::is_control) {
            let message = "a key holds no control character and at most 4096 bytes";
            return Err(AdminError::KeyRefused(message.into()));
        }
        let _keys = self
            .keys
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let config = &self.dirs.config_dir;
        let replaced =
            auth::load_store(config).is_ok_and(|store| store.providers.contains_key(provider));
        auth::set_key(config, provider, key.trim()).map_err(|error| {
            AdminError::KeyRefused(format!("the key could not be stored: {error}"))
        })?;
        Ok(replaced)
    }

    /// Removes one connection's stored key, or only the key `only` when it is given. The
    /// environment variable the connection may name keeps working.
    pub fn clear_key(&self, provider: &str, only: Option<&str>) -> Result<(), AdminError> {
        let _keys = self
            .keys
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let config = &self.dirs.config_dir;
        let failed = |error: ProviderError| {
            AdminError::KeyRefused(format!("the key could not be cleared: {error}"))
        };
        if let Some(only) = only {
            let store = auth::load_store(config).map_err(failed)?;
            let stored = store.providers.get(provider);
            if stored.map(|entry| entry.api_key.as_str()) != Some(only.trim()) {
                return Err(AdminError::KeyChanged);
            }
        }
        match auth::remove_key(config, provider) {
            Ok(()) => Ok(()),
            Err(ProviderError::MissingApiKey) => Err(AdminError::Missing),
            Err(error) => Err(failed(error)),
        }
    }

    /// Everything that names `alias` right now, asked before a removal.
    pub fn usage(&self, alias: &str) -> Result<AdminModelUsage, AdminError> {
        let uses = self.uses(&self.read()?.assignments)?;
        // One read per persona; a database that cannot be read counts as none.
        let databases = self.dirs.data_dir.join("personas");
        let conversations = self
            .served()
            .iter()
            .map(|persona| databases.join(format!("{persona}.db")))
            .map(|path| HistoryStore::count_pinned(&path, alias))
            .sum();
        Ok(uses.of(alias, conversations))
    }

    pub(crate) fn catalogue(&self) -> Result<Catalogue, AdminError> {
        Ok(self.read()?.catalogue)
    }

    fn read(&self) -> Result<Documents, AdminError> {
        files::read(&self.dirs).map_err(AdminError::Unreadable)
    }

    /// Rewrites the documents under the lock every writer of `config.json` takes, after the
    /// runtime's own rules accepted them. `revision`, when given, must be the one they are at.
    fn edit(
        &self,
        revision: Option<&str>,
        change: impl FnOnce(&mut Documents) -> Result<(), AdminError>,
    ) -> Result<(), AdminError> {
        let _lock = withnav_harness::settings::lock(&self.dirs.config_dir)
            .map_err(|error| error.to_string())?;
        let mut documents = self.read()?;
        if revision.is_some_and(|revision| revision != documents.revision()) {
            return Err(AdminError::Stale);
        }
        change(&mut documents)?;
        let named: BTreeMap<String, String> = self.persona_models().into_iter().collect();
        let personas: Vec<(String, Option<String>)> = self
            .served()
            .into_iter()
            .map(|persona| {
                let model = named.get(&persona).cloned();
                (persona, model)
            })
            .collect();
        runtime::accepts(&documents, &personas).map_err(|error| {
            AdminError::Refused(vec![Diagnostic::new("runtime_refused", "", error)])
        })?;
        Ok(files::write(&self.dirs, &documents)?)
    }

    /// The connections this write would let send a usable secret to an address it was not sent to
    /// before: a stored key or a set environment variable, behind a connection whose address moves,
    /// whose `api_key_env` now names another variable, or that is new. A stored header can hold a
    /// secret as well as the key does, and it follows the address. Each diagnostic's path names
    /// the field that changed.
    fn redirected(&self, before: &Catalogue, after: &Catalogue) -> Vec<Diagnostic> {
        let redirected = after.providers.iter().filter_map(|(name, provider)| {
            let previous = before.providers.get(name);
            let changed = match previous {
                None => "base_url",
                Some(previous) if previous.base_url != provider.base_url => "base_url",
                Some(previous) if previous.api_key_env != provider.api_key_env => "api_key_env",
                Some(_) => return None,
            };
            let carries_header = changed == "base_url"
                && previous.is_some_and(|previous| {
                    provider.headers.iter().any(|(header, value)| {
                        previous.headers.iter().any(|(stored, old)| {
                            stored.eq_ignore_ascii_case(header) && old == value
                        })
                    })
                });
            let usable = carries_header
                || self.credential(name, provider.api_key_env.as_deref())
                    != CredentialState::Missing;
            usable.then(|| {
                let message = format!(
                    "{name} has a usable key (stored, or in its environment variable) or a stored \
                     header, and this edit would send it somewhere it was not sent before; confirm \
                     that this connection may use it"
                );
                let path = format!("/providers/{name}/{changed}");
                Diagnostic::new("redirect_unconfirmed", &path, message)
            })
        });
        redirected.collect()
    }

    /// Where the connection's key comes from, following the runtime's own precedence.
    fn credential(&self, provider: &str, api_key_env: Option<&str>) -> CredentialState {
        match auth::key_source(&self.dirs.config_dir, provider, api_key_env) {
            Ok("auth_store") => CredentialState::Stored,
            Ok("environment") => CredentialState::Environment,
            _ => CredentialState::Missing,
        }
    }

    fn changed_at(&self) -> Option<String> {
        let files = [
            self.dirs.models_path(),
            self.dirs.config_dir.join("config.json"),
        ];
        let modified = files
            .iter()
            .filter_map(|file| std::fs::metadata(file).and_then(|m| m.modified()).ok())
            .max()?;
        instant::text(probe::millis(modified))
    }

    fn core(&self) -> Option<Arc<HostCore>> {
        self.core.as_ref().and_then(Weak::upgrade)
    }

    /// The roster served now, else the one the next start would load.
    fn roster(&self) -> Arc<Roster> {
        match self.core() {
            Some(core) => core.live.current(),
            None => Arc::new(
                Roster::load(&self.dirs.personas_dir).unwrap_or_else(|_| Roster::builtin()),
            ),
        }
    }

    /// Every persona that serves conversations.
    fn served(&self) -> BTreeSet<String> {
        let id = |persona: &Persona| persona.id().to_owned();
        match self.core() {
            Some(core) => core.services().iter().map(|(p, _)| id(p)).collect(),
            None => self.roster().personas().map(id).collect(),
        }
    }

    /// The personas whose definition names a model, as `(persona, alias)`.
    fn persona_models(&self) -> Vec<(String, String)> {
        let personas_dir = &self.dirs.personas_dir;
        self.roster()
            .personas()
            .filter_map(|persona| {
                let file = crate::personas::definition_file(personas_dir, persona);
                let text = std::fs::read_to_string(file).ok()?;
                let model = crate::personas::model_of(&text)?;
                Some((persona.id().to_owned(), model))
            })
            .collect()
    }

    fn uses(&self, assignments: &Assignments) -> Result<uses::Uses, AdminError> {
        let by_alias = |list: Vec<(String, String)>| {
            list.into_iter()
                .map(|(name, alias)| (alias, name))
                .collect()
        };
        Ok(uses::Uses::new(
            assignments,
            by_alias(self.persona_models()),
            by_alias(self.engine.workflow_models()?),
        ))
    }

    /// The persona definitions a replacement of `from` by `to` rewrites, or `restore` puts back,
    /// holding the persona editor until they are published.
    async fn persona_edits(
        &self,
        from: &str,
        to: &str,
        restore: Option<&PersonaEdits>,
    ) -> Result<Option<ModelBatch>, String> {
        if let Some(core) = self.core() {
            let editor = PersonaEditor::new(core);
            return Ok(Some(editor.prepare_model_batch(from, to, restore).await?));
        }
        if self.persona_models().iter().any(|(_, model)| model == from)
            || restore.is_some_and(|edits| !edits.is_empty())
        {
            return Err("the persona editor is not running".into());
        }
        Ok(None)
    }
}

impl crate::persona_host::PersonaHost {
    /// The administration of the models over this host.
    pub fn model_admin(&self) -> Arc<HostAdmin> {
        HostAdmin::over(self.core())
    }
}
