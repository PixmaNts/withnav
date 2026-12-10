//! The personal assistant: a second product on the WithNav session harness, with its own
//! executable, directories and session composition, and no editor.
//!
//! - [`dirs`]: where it keeps its configuration and data, apart from WithNav's.
//! - [`profile`]: its contract, agent, tool ceiling and flow catalogue.
//! - [`host`]: the session service started over both, answering the owner or analysing an
//!   external observation.
//! - [`persona_host`], [`ask`]: the Coordinator, Budget, Ops and Shopper, each in its own session
//!   service, answering the owner from the web app's Ask and from Telegram.
//! - [`settings`], [`mailbox`], [`facts`], [`store`], [`routine`]: the daily mail digest, from
//!   a read-only mailbox to a locally delivered digest, with its state in its own work store.

pub mod api;
pub mod ask;
pub mod assets;
pub mod auth;
pub mod channels;
pub mod decision_flows;
pub mod demo_home;
pub mod dirs;
pub mod domain;
pub mod facts;
pub mod gateway;
pub mod host;
pub mod mail;
pub mod mailbox;
pub mod pairing;
pub mod persona_host;
pub mod persona_mcp;
pub mod personas;
pub mod profile;
pub mod routine;
pub mod seed;
pub mod settings;
pub mod store;
pub mod web;
pub mod workflow;

pub use dirs::AssistantDirs;
pub use host::{Assistant, HostError, ObservationKind, Reply};
