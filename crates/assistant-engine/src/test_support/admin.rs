//! A scripted administration environment: two documents in memory, a credential per connection, no
//! file written and no provider contacted. It is what the engine's own tests need, and never a
//! substitute for the host's real one (which parses with the provider crate).

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use assistant_api::admin::{AdminConnectionTest, CredentialState};
use assistant_core::admin::Provider;

use crate::ports::admin::{
    AdminEnvironment, AnnouncedModel, Materialised, PersonaModel, StoredDocuments,
};

/// What one document write did to the fake's memory: the runtime's shapes, as the host was given
/// them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Writes {
    pub catalogue: Option<serde_json::Value>,
    pub assignments: Option<serde_json::Value>,
    pub count: usize,
}

/// In-memory administration state, with what the host would hold on disk.
#[derive(Default)]
pub struct ScriptedAdmin {
    /// The bytes a home already has on disk, as `read_documents` reports them.
    documents: Mutex<StoredDocuments>,
    /// What was last written, and how many writes happened.
    writes: Mutex<Writes>,
    /// The connections whose key is stored.
    keys: Mutex<BTreeMap<String, String>>,
    /// The environment variables that would be set, per connection.
    environments: Mutex<BTreeMap<String, String>>,
    /// The personas' own model choices.
    personas: Mutex<Vec<PersonaModel>>,
    /// What each connection announces; a missing entry announces nothing.
    announced: Mutex<BTreeMap<String, Vec<AnnouncedModel>>>,
    /// The connections whose probe fails, with the message the operator would read.
    failing: Mutex<BTreeMap<String, String>>,
    /// Write failures, so a test can prove nothing is stored when the files cannot be written.
    refuse_write: Mutex<Option<String>>,
    conversations: Mutex<BTreeMap<String, u64>>,
}

impl ScriptedAdmin {
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// The files a home already has, as bytes.
    pub fn with_documents(
        self: &Arc<Self>,
        catalogue: Option<Vec<u8>>,
        assignments: Option<Vec<u8>>,
    ) -> Arc<Self> {
        *self.documents.lock().unwrap() = StoredDocuments {
            catalogue,
            assignments,
        };
        Arc::clone(self)
    }

    pub fn with_key(self: &Arc<Self>, provider: &str, key: &str) -> Arc<Self> {
        self.keys
            .lock()
            .unwrap()
            .insert(provider.to_owned(), key.to_owned());
        Arc::clone(self)
    }

    pub fn with_environment_key(self: &Arc<Self>, provider: &str, variable: &str) -> Arc<Self> {
        self.environments
            .lock()
            .unwrap()
            .insert(provider.to_owned(), variable.to_owned());
        Arc::clone(self)
    }

    pub fn with_persona_model(self: &Arc<Self>, persona: &str, model: &str) -> Arc<Self> {
        self.personas.lock().unwrap().push(PersonaModel {
            persona: persona.to_owned(),
            model: model.to_owned(),
        });
        Arc::clone(self)
    }

    pub fn announcing(self: &Arc<Self>, provider: &str, models: Vec<AnnouncedModel>) -> Arc<Self> {
        self.announced
            .lock()
            .unwrap()
            .insert(provider.to_owned(), models);
        Arc::clone(self)
    }

    pub fn failing(self: &Arc<Self>, provider: &str, message: &str) -> Arc<Self> {
        self.failing
            .lock()
            .unwrap()
            .insert(provider.to_owned(), message.to_owned());
        Arc::clone(self)
    }

    pub fn refusing_writes(self: &Arc<Self>, message: &str) -> Arc<Self> {
        *self.refuse_write.lock().unwrap() = Some(message.to_owned());
        Arc::clone(self)
    }

    pub fn with_conversations(self: &Arc<Self>, alias: &str, count: u64) -> Arc<Self> {
        self.conversations
            .lock()
            .unwrap()
            .insert(alias.to_owned(), count);
        Arc::clone(self)
    }

    pub fn writes(&self) -> Writes {
        self.writes.lock().unwrap().clone()
    }

    pub fn stored_key(&self, provider: &str) -> Option<String> {
        self.keys.lock().unwrap().get(provider).cloned()
    }
}

impl AdminEnvironment for ScriptedAdmin {
    fn read_documents(&self) -> Result<StoredDocuments, String> {
        Ok(self.documents.lock().unwrap().clone())
    }

    fn write_documents(
        &self,
        catalogue: &serde_json::Value,
        assignments: &serde_json::Value,
    ) -> Result<(Materialised, Materialised), String> {
        if let Some(message) = self.refuse_write.lock().unwrap().clone() {
            return Err(message);
        }
        let mut writes = self.writes.lock().unwrap();
        writes.catalogue = Some(catalogue.clone());
        writes.assignments = Some(assignments.clone());
        writes.count += 1;
        drop(writes);
        *self.documents.lock().unwrap() = StoredDocuments {
            catalogue: Some(catalogue.to_string().into_bytes()),
            assignments: Some(assignments.to_string().into_bytes()),
        };
        Ok((Materialised::Written, Materialised::Written))
    }

    fn documents_match(
        &self,
        catalogue: &serde_json::Value,
        assignments: &serde_json::Value,
    ) -> bool {
        let documents = self.documents.lock().unwrap();
        let same = |stored: &Option<Vec<u8>>, wanted: &serde_json::Value| match stored {
            None => false,
            Some(bytes) => serde_json::from_slice::<serde_json::Value>(bytes)
                .is_ok_and(|value| value == *wanted),
        };
        same(&documents.catalogue, catalogue) && same(&documents.assignments, assignments)
    }

    fn credential(&self, provider: &str, _api_key_env: Option<&str>) -> CredentialState {
        // A configured environment variable is a name, not proof that it is set: only the ones a
        // test declared as present count.
        if self.keys.lock().unwrap().contains_key(provider) {
            return CredentialState::Stored;
        }
        if self.environments.lock().unwrap().contains_key(provider) {
            return CredentialState::Environment;
        }
        CredentialState::Missing
    }

    fn store_key(&self, provider: &str, key: &str) -> Result<bool, String> {
        let replaced = self
            .keys
            .lock()
            .unwrap()
            .insert(provider.to_owned(), key.to_owned())
            .is_some();
        Ok(replaced)
    }

    fn clear_key(&self, provider: &str) -> Result<bool, String> {
        Ok(self.keys.lock().unwrap().remove(provider).is_some())
    }

    fn discover<'a>(
        &'a self,
        provider: &'a str,
        _entry: &'a Provider,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<AnnouncedModel>, String>> + Send + 'a>> {
        Box::pin(async move {
            if let Some(message) = self.failing.lock().unwrap().get(provider).cloned() {
                return Err(message);
            }
            Ok(self
                .announced
                .lock()
                .unwrap()
                .get(provider)
                .cloned()
                .unwrap_or_default())
        })
    }

    fn test_connection<'a>(
        &'a self,
        provider: &'a str,
        entry: &'a Provider,
    ) -> Pin<Box<dyn Future<Output = AdminConnectionTest> + Send + 'a>> {
        Box::pin(async move {
            let started = std::time::Instant::now();
            match self.discover(provider, entry).await {
                Ok(models) => AdminConnectionTest {
                    provider: provider.to_owned(),
                    ok: true,
                    status: Some(200),
                    models: Some(models.len()),
                    error: None,
                    elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(0),
                },
                Err(error) => AdminConnectionTest {
                    provider: provider.to_owned(),
                    ok: false,
                    status: None,
                    models: None,
                    error: Some(error),
                    elapsed_ms: 0,
                },
            }
        })
    }

    fn persona_models(&self) -> Vec<PersonaModel> {
        self.personas.lock().unwrap().clone()
    }

    fn conversations_on(&self, alias: &str) -> u64 {
        self.conversations
            .lock()
            .unwrap()
            .get(alias)
            .copied()
            .unwrap_or(0)
    }
}
