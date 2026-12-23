//! What the engine needs from the host to administer providers, models and assignments.
//!
//! The engine owns the document, its revision and its audit trail. Everything that touches the
//! machine's files, its credential store or a conversation database belongs to the host and is
//! reached through this boundary, so the engine never learns how a key is stored or which client
//! the harness uses.
//!
//! Every method is synchronous and short: the caller runs it off the async runtime, and a slow
//! file system must not hold the engine's writer. A failure is a message for the operator that
//! never quotes a secret.

use assistant_api::admin::{AdminConnectionTest, CredentialState};
use assistant_core::admin::Provider;
use serde_json::Value;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;

/// Persona ids and their exact bytes before and after a validated edit.
pub type PersonaEdits = BTreeMap<String, (Vec<u8>, Vec<u8>)>;
/// A host's asynchronous preparation of the persona portion of a save.
pub type PreparePersonaEdits<'a> =
    Pin<Box<dyn Future<Output = Result<Box<dyn PersonaEditBatch>, String>> + Send + 'a>>;

/// What the runtime's own files currently hold, as they were read at start.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoredDocuments {
    /// The bytes of `config/models.json`, when it exists.
    pub catalogue: Option<Vec<u8>>,
    /// The bytes of `config/config.json`, when it exists.
    pub assignments: Option<Vec<u8>>,
}

/// One model a connection announces in its own catalogue.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AnnouncedModel {
    /// The upstream id, verbatim.
    pub id: String,
    pub context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub supports_tools: bool,
    /// The effort tiers the connection reports, when it reports any.
    pub effort_tiers: Vec<String>,
}

/// A persona that names a model of its own.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PersonaModel {
    pub persona: String,
    pub model: String,
}

/// What the engine asks of its host to administer providers and models.
pub trait AdminEnvironment: Send + Sync {
    /// Validate edits while reserving the persona editor until the administration save settles.
    fn prepare_persona_edits<'a>(
        &'a self,
        _from: &'a str,
        _to: &'a str,
        _restore: Option<&'a PersonaEdits>,
    ) -> PreparePersonaEdits<'a> {
        Box::pin(async { Ok(Box::new(EmptyPersonaEdits) as Box<dyn PersonaEditBatch>) })
    }

    /// Install runtime files and prepared persona files under the same journal.
    fn install_replacement(
        &self,
        catalogue: &Value,
        assignments: &Value,
        revision: u64,
        edits: &PersonaEdits,
    ) -> Result<StoredDocuments, String> {
        let _ = revision;
        if !edits.is_empty() {
            return Err("the host cannot save persona edits".into());
        }
        self.install_documents(catalogue, assignments)
    }

    /// A replacement journal's expected revision, if present.
    fn replacement_journal_revision(&self) -> Result<Option<u64>, String> {
        Ok(None)
    }

    /// Repair the persona portion of a replacement journal before the roster loads.
    fn repair_persona_edits(&self, _committed: bool) -> Result<(), String> {
        Ok(())
    }
    /// The files as they are now, or an error naming the path that could not be read.
    fn read_documents(&self) -> Result<StoredDocuments, String>;

    /// Check the runtime's shapes (`catalogue` as `models.json` reads it, `assignments` as the
    /// assistant-owned keys of `config.json`) with the runtime's own rules, writing nothing: the
    /// provider crate's parser for the catalogue, and the session runtime's assignment resolver for
    /// every agent, layer and persona's default agent. The admin document's own validation is a
    /// subset of these rules, so a document it accepts can still leave a persona unable to open a
    /// conversation; this is the check that prevents it.
    fn validate_documents(&self, catalogue: &Value, assignments: &Value) -> Result<(), String>;

    /// Replace both files with the materialised documents and return what they held before.
    ///
    /// Both byte strings are prepared before either file is replaced, and a journal holding the
    /// previous bytes is written first, so a save interrupted between the two replacements is
    /// repaired at the next start ([`AdminEnvironment::interrupted_save`]). When the second
    /// replacement fails the first is put back before the error returns. The assistant-owned keys
    /// of `config.json` are replaced and every other key of that file is kept.
    fn install_documents(
        &self,
        catalogue: &Value,
        assignments: &Value,
    ) -> Result<StoredDocuments, String>;

    /// Put both files back to `previous` (a file that did not exist is removed again), after the
    /// database refused the save the files were installed for.
    fn restore_documents(&self, previous: &StoredDocuments) -> Result<(), String>;

    /// The save the files were installed for is committed or rolled back: drop its journal.
    fn settle_documents(&self);

    /// The journal of a save interrupted between the file replacements and the database commit,
    /// with the files as they were before it.
    fn interrupted_save(&self) -> Option<StoredDocuments>;

    /// Whether the files still hold those exact bytes: `false` means someone edited them by hand,
    /// and the next accepted write overwrites that edit.
    fn documents_match(&self, catalogue: &Value, assignments: &Value) -> bool;

    /// Where `provider`'s credential comes from, following the runtime's own precedence.
    fn credential(&self, provider: &str, api_key_env: Option<&str>) -> CredentialState;

    /// Store `key` for `provider` in the host's private credential store.
    fn store_key(&self, provider: &str, key: &str) -> Result<bool, String>;

    /// Remove `provider`'s stored key, or only the key `only` when it is given, in one operation:
    /// a key stored meanwhile is never lost. `false` when there was no such key.
    fn clear_key(&self, provider: &str, only: Option<&str>) -> Result<bool, String>;

    /// The models `provider` announces, read from its catalogue endpoint. A failure is a message
    /// for the operator that never quotes the key or the upstream body.
    fn discover<'a>(
        &'a self,
        provider: &'a str,
        entry: &'a Provider,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<AnnouncedModel>, String>> + Send + 'a>>;

    /// One connectivity probe: the model list is requested, nothing is inferred and nothing is
    /// stored. The elapsed time is measured around the request.
    fn test_connection<'a>(
        &'a self,
        provider: &'a str,
        entry: &'a Provider,
    ) -> Pin<Box<dyn Future<Output = AdminConnectionTest> + Send + 'a>>;

    /// The personas whose definition names a model, newest state included.
    fn persona_models(&self) -> Vec<PersonaModel>;

    /// How many conversations are currently pinned to `alias`.
    fn conversations_on(&self, alias: &str) -> u64;
}

/// A checked persona batch and its live publication step.
pub trait PersonaEditBatch: Send {
    fn files(&self) -> &PersonaEdits;
    fn publish(self: Box<Self>);
}

struct EmptyPersonaEdits;
impl PersonaEditBatch for EmptyPersonaEdits {
    fn files(&self) -> &PersonaEdits {
        static EMPTY: PersonaEdits = BTreeMap::new();
        &EMPTY
    }
    fn publish(self: Box<Self>) {}
}
