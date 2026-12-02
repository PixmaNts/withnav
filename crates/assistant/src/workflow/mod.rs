//! Invoice tracking: one typed, hard-coded workflow runtime over the domain store.
//!
//! This is not a general workflow engine. It runs exactly one step sequence (extract an invoice
//! from mail, create a bill item, attach the mail as evidence, schedule a reminder, wait until
//! the owner marks it paid) and matches later receipts to the bills it created. Any other
//! definition, step or permission is refused, never approximated.
//!
//! - [`model`]: the typed mail observation, the extraction port and the clock.
//! - [`extraction`]: an async local model adapter that prepares a synchronous extraction port.
//! - [`mandate`]: effects, standing mandates and the authority a run acts under.
//! - [`definition`]: the one workflow definition this runtime accepts.
//! - [`runtime`]: admission, deduplication, continuation and owner answers.
//!
//! Safety properties:
//! - External mail reaches only the [`model::ExtractionPort`], which has no store or effect
//!   handle. The effect-capable runtime sees typed, validated facts and never stores the mail
//!   subject, sender or body.
//! - Every transition commits its entities, domain events and the observation record in one
//!   immediate SQLite transaction in `work.db`, so a replayed mail or a restart never doubles an
//!   effect.
//! - A run is pinned to the workflow version it was admitted under; activating a later version
//!   changes neither its steps nor its grant.
//! - Each effect needs both the persona's typed standing mandate and the pinned version's grant.
//! - The runtime never pays, sends or deletes; the separate extraction adapter contacts only its
//!   configured loopback endpoint, whose operator must ensure it does not forward mail elsewhere.

pub(crate) mod api;
pub mod authoring;
pub mod bridge;
pub mod definition;
pub(crate) mod edit;
pub mod edit_tools;
pub mod extraction;
pub mod mandate;
pub mod model;
pub mod runtime;
pub(crate) mod setup;
pub(crate) mod studio;

#[cfg(test)]
mod tests;

pub use definition::{InvoiceDefinition, RUNTIME_ID, SUPPORTED_STEPS};
pub use mandate::{Authority, Denial, Effect, OwnerGrant, StandingMandate, set_mandate};
pub use model::{
    Clock, Extraction, ExtractionError, ExtractionPort, InvoiceFacts, ReceiptFacts, SystemClock,
    UntrustedMail,
};
pub use runtime::{
    Answered, InvoiceRuntime, Observed, Outcome, ReceiptQuestion, Refusal, Resolution,
    ResumeReport, Transition, WorkflowError,
};
