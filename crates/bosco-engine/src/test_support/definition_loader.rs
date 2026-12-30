//! In-memory test fixtures, not an approval or activation store.

use std::collections::HashMap;

use serde_json::Value;

/// A test starts empty and must install each definition explicitly. These
/// values cannot activate a workflow: the production definition store and
/// approval path do not exist yet.
#[derive(Debug, Default)]
pub struct DefinitionFixtures {
    definitions: HashMap<String, Value>,
}

impl DefinitionFixtures {
    pub fn install(&mut self, id: impl Into<String>, definition: Value) -> Option<Value> {
        self.definitions.insert(id.into(), definition)
    }

    pub fn get(&self, id: &str) -> Option<&Value> {
        self.definitions.get(id)
    }
}

#[cfg(test)]
mod tests {
    use super::DefinitionFixtures;

    #[test]
    fn definitions_require_explicit_fixture_installation() {
        let mut fixtures = DefinitionFixtures::default();
        assert!(fixtures.get("receipt").is_none());
        let definition = serde_json::json!({"kind": "workflow"});
        assert!(fixtures.install("receipt", definition.clone()).is_none());
        assert_eq!(fixtures.get("receipt"), Some(&definition));
        assert!(DefinitionFixtures::default().get("receipt").is_none());
    }
}
