//! Grant decisions only; the authoritative definition projection and transaction are pending.

use std::collections::BTreeSet;

/// A fully qualified right. Its holder and source definition are supplied separately.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Right {
    pub target_kind: String,
    pub target_id: String,
    pub action: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DerivedGrant {
    pub definition_version: u64,
    pub right: Right,
    pub revoked: bool,
}

/// Derive only from an already authenticated active-definition projection.
/// Every historical owner revocation for the same holder/right must be supplied;
/// otherwise this pure helper cannot prevent restoration.
pub fn derive(
    version: u64,
    active_rights: &BTreeSet<Right>,
    owner_revoked: &BTreeSet<Right>,
) -> Vec<DerivedGrant> {
    active_rights
        .iter()
        .map(|right| DerivedGrant {
            definition_version: version,
            right: right.clone(),
            revoked: owner_revoked.contains(right),
        })
        .collect()
}

/// Output-only projection: a direct execute or read_outputs grant permits the
/// output, but never represents permission to read workflow inputs.
pub fn may_read_outputs(grants: &[DerivedGrant], workflow_id: &str) -> bool {
    grants.iter().any(|grant| {
        !grant.revoked
            && grant.right.target_kind == "workflow"
            && grant.right.target_id == workflow_id
            && matches!(grant.right.action.as_str(), "execute" | "read_outputs")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supplied_revocation_remains_narrowed_across_versions() {
        let right = Right {
            target_kind: "workflow".into(),
            target_id: "wf".into(),
            action: "execute".into(),
        };
        let active = BTreeSet::from([right.clone()]);
        let revoked = BTreeSet::from([right]);
        let v1 = derive(1, &active, &BTreeSet::new());
        assert!(may_read_outputs(&v1, "wf"));
        let v2 = derive(2, &active, &revoked);
        assert_eq!(v2[0].definition_version, 2);
        assert!(!may_read_outputs(&v2, "wf"));
        assert!(!may_read_outputs(&v1, "other"));
    }
}
