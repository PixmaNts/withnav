//! N0: the typed Python expression subset used for conditions, filters and small computed values.
//!
//! What an accepted expression computes is what CPython computes; anything whose result cannot be
//! guaranteed identical is refused at validation. This module currently holds the syntax stage:
//! text to subset AST, with a refusal code per construct outside the subset. Type, schema and guard
//! checks and the evaluator build on this AST.

pub mod diagnostics;
pub mod syntax;
