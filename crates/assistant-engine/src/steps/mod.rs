//! Pure control-flow decisions, without a store or an expression interpreter.

pub mod branch;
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
