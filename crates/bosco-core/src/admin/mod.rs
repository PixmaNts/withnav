//! The administration document: provider connections, model aliases and role assignments, as the
//! owner edits them in the web app instead of hand-writing `models.json` and `config.json`.
//!
//! This module owns the shape and the validation of those documents, and nothing else: no file is
//! read or written, no key is handled, no provider is contacted. The engine stores the documents in
//! its `setting` table and the host materialises them into the files the session runtime already
//! parses, so one rule holds everywhere: a document accepted here is one the runtime can load, and
//! the host re-parses the materialised bytes with the provider crate before committing.
//!
//! A proxy is not a special case. A provider is a base URL, a credential reference and optional
//! headers; a model is an opaque id inside a gateway, so `omniroute/combo/claude-opus-5-5` is an
//! ordinary entry and nothing assumes an upstream vendor per connection.

pub(crate) mod assignments;
pub(crate) mod catalogue;

use crate::api::web::Diagnostic;

pub use assignments::Assignments;
pub use catalogue::{Api, CatalogFormat, Catalogue, Provider};
pub use catalogue::{Capability, CapabilitySource, Model, ReasoningHistory};

/// What one document write came to: the accepted document, or every reason it was refused.
pub enum Checked<T> {
    Ok(T),
    Invalid(Vec<Diagnostic>),
}

impl<T> Checked<T> {
    /// The document, when it was accepted; a refusal keeps its diagnostics.
    pub fn accepted(self) -> Option<T> {
        match self {
            Self::Ok(document) => Some(document),
            Self::Invalid(_) => None,
        }
    }
}

/// The `setting` key the catalogue document lives under.
pub const CATALOGUE_KEY: &str = "admin.catalogue.v1";
/// The `setting` key the assignments document lives under.
pub const ASSIGNMENTS_KEY: &str = "admin.assignments.v1";
/// The document language this module understands.
pub(crate) const VERSION: u64 = 1;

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
