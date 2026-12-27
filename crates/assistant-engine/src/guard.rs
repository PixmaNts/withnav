/// Proof that the guard committed an effect's dispatch record.
///
/// Its constructor requires a commit witness, which only the store's dispatch transaction
/// creates. The permit is bound to one effect key and is consumed by an actuator call.
///
/// It cannot be constructed by a caller:
///
/// ```compile_fail
/// use assistant_engine::Permit;
/// let permit = Permit { effect_key: "effect".into() };
/// ```
///
/// Nor can it be cloned or copied:
///
/// ```compile_fail
/// use assistant_engine::Permit;
/// fn clone_permit(permit: &Permit) -> Permit { permit.clone() }
/// ```
///
/// ```compile_fail
/// use assistant_engine::Permit;
/// fn reuse(permit: Permit) {
///     let spent = permit;
///     let spent_again = permit;
/// }
/// ```
#[derive(Debug)]
pub struct Permit {
    effect_key: String,
}

impl Permit {
    /// The effect key written by the guard as dispatching.
    pub fn effect_key(&self) -> &str {
        &self.effect_key
    }

    /// Convert a committed dispatch witness into its single-use permit.
    pub(crate) fn issue(committed: Dispatching) -> Self {
        Self {
            effect_key: committed.effect_key,
        }
    }
}

/// Witness that a dispatch transaction committed `dispatching` for this effect.
/// Only the transaction that commits it creates it, after commit; a snapshot decision
/// cannot authorize dispatch.
pub(crate) struct Dispatching {
    effect_key: String,
}

impl Dispatching {
    /// Called by the store's effect transaction alone, once it has committed `dispatching` for
    /// `effect_key` under the run's fence and the workflow's approved right
    /// (`Store::begin_tool_effect`).
    pub(crate) fn committed(effect_key: String) -> Self {
        Self { effect_key }
    }
}
