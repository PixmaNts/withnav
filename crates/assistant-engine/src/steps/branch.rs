//! Branch selection through a supplied condition evaluator.

use super::ConditionEvaluator;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Branch {
    Then,
    Else,
}

pub fn select<E: ConditionEvaluator>(
    evaluator: &E,
    expression: &E::Expression,
    context: &E::Context,
) -> Result<Branch, E::Error> {
    evaluator
        .evaluate(expression, context)
        .map(|value| if value { Branch::Then } else { Branch::Else })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake;
    impl ConditionEvaluator for Fake {
        type Expression = str;
        type Context = bool;
        type Error = &'static str;
        fn evaluate(&self, expression: &str, context: &bool) -> Result<bool, Self::Error> {
            if expression == "fail" {
                Err("evaluation failed")
            } else {
                Ok(*context)
            }
        }
    }

    #[test]
    fn branch_propagates_evaluator_result_and_errors() {
        assert_eq!(select(&Fake, "condition", &true), Ok(Branch::Then));
        assert_eq!(select(&Fake, "condition", &false), Ok(Branch::Else));
        assert_eq!(select(&Fake, "fail", &false), Err("evaluation failed"));
    }
}
