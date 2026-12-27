//! N0: the typed Python expression subset used for conditions, filters and small computed values.
//!
//! What an accepted expression computes is what CPython computes; anything whose result cannot be
//! guaranteed identical is refused at validation. Stages: `syntax` parses text to the subset AST with
//! a refusal code per construct outside the subset; `schema` turns declared JSON Schema types into
//! checker types; `check` refuses unknown names and fields, type mismatches and unguarded reads of
//! values that may be `None`. The evaluator builds on the checked AST.

pub mod check;
pub(crate) mod dates;
pub mod diagnostics;
pub mod eval;
pub mod schema;
pub mod syntax;
pub mod value;
