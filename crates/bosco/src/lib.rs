//! The personal assistant: a second product on the WithNav session harness, with its own
//! executable, directories and session composition, and no editor.
//!
//! - [`acp`]: drive a declared outside agent over the Agent Client Protocol.
//! - [`dirs`]: where it keeps its configuration and data, apart from WithNav's.
//! - [`web`]: the engine host: the embedded web app and the owner's `/api/v1/` routes over
//!   `engine.db`, with browser [`pairing`] and bearer [`auth`].
//! - [`public_access`]: the address browsers open, the proxies in front of the host and the client
//!   they name.
//! - `bar`: the owner's bar of pages, kept for all his devices.
//! - [`backup`]: a consistent, private copy of a home, with its manifest.
//! - [`restore`]: restore a backup into a fresh home after verifying every file.
//! - [`service`]: write the systemd user unit and private env template.
//! - [`health`]: engine counts, schema and quick check for the owner and the CLI.
//! - [`profile`]: its contract, agent, tool ceiling and flow catalogue.
//! - [`host`]: the session service started over both, answering the owner or analysing an
//!   external observation.
//! - [`persona_host`], [`persona_mcp`], [`personas`]: Bosco, Budget, Ops and Shopper,
//!   each in its own session service; [`off_conversation`]: what they do outside one;
//!   [`engine_tools`]: Bosco's reads of the engine and its task creation; [`grants`]:
//!   the tool gate that checks each of their actions against the persona's grants.

pub mod acp;
pub mod acp_agents;
pub mod admin;
mod administration;
mod agent_asks;
mod agent_work;
pub mod apps;
pub mod assets;
pub mod auth;
pub mod auto_backup;
pub mod backup;
pub(crate) mod bar;
pub(crate) mod connections;
pub mod credentials;
pub(crate) mod decision_models;
pub mod delegation;
pub mod dirs;
pub mod displays;
pub mod engine_tools;
pub mod grants;
pub mod health;
pub mod host;
pub mod introspection;
pub mod journal;
pub mod n1;
pub mod note_runs;
pub mod off_conversation;
pub mod oidc;
pub mod pairing;
pub(crate) mod password;
pub(crate) mod persona_agents;
pub mod persona_editor;
pub(crate) mod persona_files;
pub mod persona_host;
pub mod persona_lifecycle;
pub mod persona_mcp;
pub mod persona_readers;
pub(crate) mod persona_tools;
pub(crate) mod persona_update;
pub mod personas;
pub(crate) mod private_file;
pub mod profile;
pub(crate) mod proposals;
pub mod public_access;
pub mod restart;
pub mod restore;
pub mod restored;
pub mod scheduled_task_tools;
pub mod scheduled_tasks;
mod secret_requests;
pub mod secrets;
pub mod service;
mod session_tools;
pub mod settings;
pub mod settings_tools;
mod shipped_skills;
pub(crate) mod source_fetch;
pub(crate) mod source_run;
pub(crate) mod source_schedule;
mod task_run;
pub mod task_turns;
pub mod telegram;
mod tools;
pub mod vault;
pub mod web;
pub mod workflow_tools;

/// What `bosco --version`, the health facts and the administration call the installed version: the
/// release the workflow built (`BOSCO_RELEASE_VERSION`), the version a Nix package was made from
/// (`BOSCO_PACKAGE_VERSION`; the crate's own number is not the product's), else the crate's marked
/// `(dev)`, so two local builds can still be told apart.
pub const VERSION: &str = match (
    option_env!("BOSCO_RELEASE_VERSION"),
    option_env!("BOSCO_PACKAGE_VERSION"),
) {
    (Some(version), _) | (_, Some(version)) if !version.is_empty() => version,
    _ => concat!(env!("CARGO_PKG_VERSION"), " (dev)"),
};

pub use dirs::BoscoDirs;
pub use host::{Bosco, HostError, Reply};
