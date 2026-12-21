// The shared session harness lives in `withnav-harness`; its modules are re-exported here so
// every `withnav::<module>` path the binary, the tests and the extensions use keeps resolving.
pub(crate) use withnav_harness::answer_json;
pub use withnav_harness::{
    agent, assignments, bus, error, flows, jsonl, layers, mcp, memory, paths, permission, provider,
    render, secrets, session, settings, tools, workspace,
};

pub mod app;
pub mod navigator;
pub mod server;
