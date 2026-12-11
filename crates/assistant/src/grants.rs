//! The assistant's host tool gate: every action of a persona's session (a dispatch, a skill
//! read, a question to the owner, a saved rule) is checked against the persona's grants as they
//! are at that moment, by their exact wire names. The harness consults the gate under every
//! decision; the service's tool ceiling still decides what is offered to the model.
//!
//! A grant never installs a tool nor answers a permission question: it only lets a call the
//! harness would run anyway go on.

use std::collections::BTreeSet;
use std::sync::Arc;

use withnav_harness::agent::host::{GateQuery, GateVerdict, ToolGate};

use crate::personas::Persona;

/// Where a persona's grants are read: native tool names and MCP wire names
/// (`mcp__<server>__<tool>`), exactly as the model calls them. Read at every check, so a
/// revocation reaches the persona's next action.
pub trait PersonaGrants: Send + Sync + std::fmt::Debug {
    /// The persona's grants now; an error refuses every action of the persona.
    fn granted(&self, persona: Persona) -> Result<BTreeSet<String>, String>;
}

/// The grants seeded in the persona roster ([`Persona::granted`]). The owner cannot change them
/// yet, so the gate they back equals each service's tool ceiling: it refuses nothing the ceiling
/// admits, and it is where a revoked grant will take effect.
#[derive(Debug, Clone, Copy, Default)]
pub struct SeededGrants;

impl PersonaGrants for SeededGrants {
    fn granted(&self, persona: Persona) -> Result<BTreeSet<String>, String> {
        Ok(persona.granted())
    }
}

/// The gate of one composition: the persona its sessions act for, or none for the tool-less
/// profile, whose sessions may take no action at all.
#[derive(Debug)]
pub(crate) struct GrantGate {
    persona: Option<Persona>,
    grants: Arc<dyn PersonaGrants>,
}

impl GrantGate {
    pub(crate) fn persona(persona: Persona, grants: Arc<dyn PersonaGrants>) -> Arc<Self> {
        Arc::new(Self {
            persona: Some(persona),
            grants,
        })
    }

    pub(crate) fn tool_less() -> Arc<Self> {
        Arc::new(Self {
            persona: None,
            grants: Arc::new(SeededGrants),
        })
    }
}

impl ToolGate for GrantGate {
    fn check(&self, query: &GateQuery<'_>) -> GateVerdict {
        let Some(persona) = self.persona else {
            return GateVerdict::Refuse("this assistant profile has no tool".into());
        };
        match self.grants.granted(persona) {
            Ok(granted) if granted.contains(query.tool) => GateVerdict::Run,
            Ok(_) => GateVerdict::Refuse(format!("not granted to {}", persona.id())),
            Err(error) => {
                // The reader's detail stays in the log: the model reads only that it failed.
                tracing::warn!(persona = persona.id(), %error, "persona grants unreadable");
                GateVerdict::Refuse(format!("the grants of {} cannot be read", persona.id()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use withnav_harness::agent::host::GatePoint;

    /// Grants a test can revoke, or make unreadable, between two checks.
    #[derive(Debug, Default)]
    struct Revocable {
        revoked: Mutex<BTreeSet<String>>,
        unreadable: Mutex<bool>,
    }

    impl PersonaGrants for Revocable {
        fn granted(&self, persona: Persona) -> Result<BTreeSet<String>, String> {
            if *self.unreadable.lock().unwrap() {
                return Err("engine.db is locked by /secret/path".into());
            }
            let revoked = self.revoked.lock().unwrap();
            Ok(persona
                .granted()
                .into_iter()
                .filter(|name| !revoked.contains(name))
                .collect())
        }
    }

    fn check(gate: &GrantGate, tool: &str) -> GateVerdict {
        gate.check(&GateQuery {
            session: "s",
            agent: None,
            point: GatePoint::Dispatch,
            call_id: Some("c"),
            tool,
            args: &serde_json::json!({}),
            target: None,
        })
    }

    // Given the seeded grants
    // When each persona's gate is asked about its granted names and others
    // Then exactly the exact wire names of its grants run: no prefix, no other persona's tool
    #[test]
    fn the_seeded_gate_runs_exactly_the_personas_grants() {
        for persona in crate::personas::CONVERSATIONAL {
            let gate = GrantGate::persona(persona, Arc::new(SeededGrants));
            for name in persona.granted() {
                assert_eq!(check(&gate, &name), GateVerdict::Run, "{persona:?} {name}");
            }
            for name in [
                "write",
                "bash",
                "task",
                "mcp__searxng__",
                "mcp__searxng__searxng_images",
                "mcp__searxng",
            ] {
                assert!(
                    matches!(check(&gate, name), GateVerdict::Refuse(_)),
                    "{persona:?} {name}"
                );
            }
        }
        assert!(matches!(
            check(&GrantGate::tool_less(), "skill"),
            GateVerdict::Refuse(_)
        ));
    }

    // Given a persona gate over revocable grants
    // When a grant is revoked between two checks, and when the grants cannot be read
    // Then the next check refuses, and an unreadable source refuses without its detail
    #[test]
    fn a_revocation_or_an_unreadable_source_refuses_the_next_check() {
        let grants = Arc::new(Revocable::default());
        let gate = GrantGate::persona(Persona::Coordinator, grants.clone());
        assert_eq!(check(&gate, "task_create"), GateVerdict::Run);
        grants.revoked.lock().unwrap().insert("task_create".into());
        assert_eq!(
            check(&gate, "task_create"),
            GateVerdict::Refuse("not granted to coordinator".into())
        );
        assert_eq!(check(&gate, "tasks_read"), GateVerdict::Run);
        *grants.unreadable.lock().unwrap() = true;
        let GateVerdict::Refuse(reason) = check(&gate, "tasks_read") else {
            panic!("an unreadable source refuses");
        };
        assert!(!reason.contains("/secret/path"), "{reason}");
    }
}
