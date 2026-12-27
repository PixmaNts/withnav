//! Isolated fixtures for unit tests and feature-enabled dev-derived profiles.

pub mod admin;
pub mod clock;
pub mod crash_points;
pub mod definition_loader;
pub mod ports;
#[cfg(all(test, unix))]
mod receiver_transaction;
pub mod sample;
