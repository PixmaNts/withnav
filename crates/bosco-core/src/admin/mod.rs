//! The administration document: provider connections, model aliases and role assignments, as the
//! owner edits them in the web app instead of hand-writing `models.json` and `config.json`.
//!
//! This module owns the shape and the validation of those documents, and nothing else: no file is
//! read or written, no key is handled, no provider is contacted. The host keeps them in the files
//! the session runtime parses.
//!
//! A proxy is not a special case. A provider is a base URL, a credential reference and optional
//! headers; a model is an opaque id inside a gateway, so `omniroute/combo/claude-opus-5-5` is an
//! ordinary entry and nothing assumes an upstream vendor per connection.

pub(crate) mod assignments;
pub(crate) mod catalogue;

pub use assignments::{AgentAssignment, Assignments};
pub use catalogue::{Api, CatalogFormat, Catalogue, Provider};
pub use catalogue::{Capability, CapabilitySource, Model, ReasoningHistory};

/// The most provider connections one home may hold.
pub(crate) const MAX_PROVIDERS: usize = 64;
/// The most model aliases one home may hold.
pub(crate) const MAX_MODELS: usize = 512;
/// The most extra headers one provider may set.
pub(crate) const MAX_HEADERS: usize = 24;
/// The most effort variants one alias may declare.
pub(crate) const MAX_VARIANTS: usize = 16;
/// The longest model id accepted, after the gateway.
pub(crate) const MAX_MODEL_ID: usize = 200;
/// The longest base URL accepted.
pub(crate) const MAX_BASE_URL: usize = 2_048;
/// One argument a variant may set is bounded like any other catalog value.
pub(crate) const MAX_VARIANT_BYTES: usize = 4_096;
