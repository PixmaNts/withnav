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
use std::future::Future;
use std::pin::Pin;

/// What the runtime's own files currently hold, as they were read at start.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoredDocuments {
    /// The bytes of `config/models.json`, when it exists.
    pub catalogue: Option<Vec<u8>>,
    /// The bytes of `config/config.json`, when it exists.
    pub assignments: Option<Vec<u8>>,
}

/// How the host materialises a document, for the paths it writes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Materialised {
    /// The bytes were written.
    Written,
    /// They were already exactly those bytes: nothing was touched.
    Unchanged,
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
    /// The files as they are now, or an error naming the path that could not be read.
    fn read_documents(&self) -> Result<StoredDocuments, String>;

    /// Materialise the runtime's shapes: `catalogue` as `models.json` reads it and `assignments`
    /// as `config.json` reads it, both already materialised by the engine from the stored document.
    /// The implementation re-parses the catalogue with the runtime's own parser before writing, so
    /// a catalogue the runtime would refuse is never installed; the assistant-owned keys of
    /// `config.json` are replaced and every other key of that file is kept.
    fn write_documents(
        &self,
        catalogue: &Value,
        assignments: &Value,
    ) -> Result<(Materialised, Materialised), String>;

    /// Whether the files still hold those exact bytes: `false` means someone edited them by hand,
    /// and the next accepted write overwrites that edit.
    fn documents_match(&self, catalogue: &Value, assignments: &Value) -> bool;

    /// Where `provider`'s credential comes from, following the runtime's own precedence.
    fn credential(&self, provider: &str, api_key_env: Option<&str>) -> CredentialState;

    /// Store `key` for `provider` in the host's private credential store.
    fn store_key(&self, provider: &str, key: &str) -> Result<bool, String>;

    /// Remove `provider`'s stored key; `false` when none was stored.
    fn clear_key(&self, provider: &str) -> Result<bool, String>;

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
