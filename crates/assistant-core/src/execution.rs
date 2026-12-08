//! Pure execution concepts.

/// How an effect in doubt may be recovered; every retry needs a new permit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectClass {
    Read,
    Idempotent,
    Verifiable,
    NonIdempotent,
}
