use super::*;

// Given workflow ids with characters a tool name cannot hold, or too long, or alike once cleaned
// When their names are derived in one session
// Then every name is a valid wire name under the pinned prefix, no two ids share one, and an
//   id that needed no change keeps its readable name
#[test]
fn pinned_names_are_valid_and_collision_safe() {
    let ids = [
        "pay-invoice",
        "pay invoice",
        "pay.invoice",
        "facture/été",
        &"long-".repeat(30),
        &format!("{}-other", "long-".repeat(30)),
    ];
    let mut taken = BTreeSet::new();
    for id in ids {
        let name = pinned_name(id, &taken);
        assert!(name.starts_with(PINNED_PREFIX), "{name}");
        assert!(name.len() <= MAX_NAME, "{name}");
        assert!(
            name.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
            "{name}"
        );
        assert!(taken.insert(name.clone()), "{name} was given twice");
    }
    assert_eq!(
        pinned_name("pay-invoice", &BTreeSet::new()),
        "mcp__Workflow__pay-invoice"
    );
    // The same id gets the same name in another session.
    assert_eq!(
        pinned_name("pay invoice", &BTreeSet::new()),
        pinned_name("pay invoice", &BTreeSet::new())
    );
}

// Given a ceiling of named tools and one with a granted server
// When it is widened for the workflow tools
// Then it still admits what it admitted, and now the two fixed names and the pinned prefix, and
//   nothing else of the pseudo server's lowercase namesake
#[test]
fn widening_adds_only_the_workflow_tools() {
    let ceiling = ToolCeiling::OnlyWithServers {
        names: ["read".to_owned()].into(),
        mcp_servers: ["searxng".to_owned()].into(),
    };
    let widened = widen(ceiling);
    for name in [
        "read",
        "mcp__searxng__search",
        WORKFLOW_SEARCH,
        WORKFLOW_CALL,
        "mcp__Workflow__pay-invoice",
    ] {
        assert!(widened.permits(name), "{name}");
    }
    for name in ["bash", "mcp__workflow__pay-invoice", "workflow_other"] {
        assert!(!widened.permits(name), "{name}");
    }
}
