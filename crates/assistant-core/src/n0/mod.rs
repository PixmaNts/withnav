//! N0: the typed Python expression subset used for conditions, filters and small computed values.
//!
//! What an accepted expression computes is what CPython computes; anything whose result cannot be
//! guaranteed identical is refused at validation. Stages: `syntax` parses text to the subset AST with
//! a refusal code per construct outside the subset; `schema` turns declared JSON Schema types into
//! the types the checker reasons with. Type checks and the evaluator build on them.

pub mod diagnostics;
pub mod schema;
pub mod syntax;
