//! The session harness shared by WithNav and the other products built on its turn loop: the agent
//! actor and its tools, the event bus, the session service and its durable history, MCP, flows,
//! permissions and the provider wiring. A host product composes its sessions through
//! [`agent::host::HostComposition`] and passes its own directories in [`session::SessionConfig`];
//! nothing here depends on an editor, the Navigator or an HTTP server.

pub mod agent;
#[doc(hidden)]
pub mod answer_json;
pub mod assignments;
pub mod bus;
pub mod error;
pub mod flows;
pub mod jsonl;
#[cfg(test)]
pub(crate) mod layer_fixture;
pub mod layers;
pub mod mcp;
pub mod memory;
pub mod paths;
pub mod permission;
pub mod provider;
pub mod render;
pub mod secrets;
pub mod session;
pub mod settings;
#[cfg(test)]
pub(crate) mod stall_probe;
pub mod tools;
pub mod workspace;
