//! Control-flow decisions and action seams, without a store or an interpreter.

pub mod actions;
pub mod branch;
pub mod call;
pub mod looping;

/// Condition evaluation is provided by the host; errors are never coerced to false.
pub trait ConditionEvaluator {
    type Expression: ?Sized;
    type Context: ?Sized;
    type Error;

    fn evaluate(
        &self,
        expression: &Self::Expression,
        context: &Self::Context,
    ) -> Result<bool, Self::Error>;
}
