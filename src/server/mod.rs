//! Local HTTP server (axum): loopback-only bind, session routes, SSE event
//! streaming and command routing. Session ownership lives in
//! [`crate::session`]; this module is the HTTP adapter over it.
//!
//! Surface: [`routes::app`] (health + session create/get), [`AppState`]
//! (the HTTP state wrapping the session service), and [`routes::serve`]
//! (loopback bind with graceful shutdown).
#[cfg(test)]
mod assignment_views_tests;
pub mod config;
mod flows;
pub(crate) mod lsp_route;
mod mcp_app;
mod memory;
pub mod owner;
pub mod pairing;
mod permissions;
pub mod routes;
pub mod session;
mod settings;
pub mod sse;
mod waiting;
mod web;

pub use config::{HttpConfig, ServerConfig, WebConfig};
pub use routes::{app, serve};
pub use session::AppState;
