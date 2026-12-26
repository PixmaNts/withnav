//! The settings tables: the administrative document's write outcome.

mod admin;

use super::{Store, StoreError};

/// What a settings write did.
#[derive(Debug, Eq, PartialEq)]
pub enum WriteResult {
    Applied(u64),
    Stale,
    Invalid,
}
