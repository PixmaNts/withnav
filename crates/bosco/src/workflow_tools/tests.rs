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

// Given a call id noted for a tool of a session
// When a later dispatch of the same tool carries no id, and the session ends
// Then the old id is never read as the later call's identity, and an ended session keeps none
#[test]
fn a_dispatch_without_an_id_never_reuses_an_earlier_one() {
    note_dispatch("s-reuse", WORKFLOW_CALL, Some("first"));
    note_dispatch("s-reuse", WORKFLOW_CALL, None);
    assert_eq!(take_dispatch("s-reuse", WORKFLOW_CALL), None);

    note_dispatch("s-ended", WORKFLOW_CALL, Some("a"));
    note_dispatch("s-ended", WORKFLOW_SEARCH, Some("b"));
    note_dispatch("s-other", WORKFLOW_CALL, Some("c"));
    forget_session("s-ended");
    assert_eq!(take_dispatch("s-ended", WORKFLOW_CALL), None);
    assert_eq!(take_dispatch("s-ended", WORKFLOW_SEARCH), None);
    assert_eq!(
        take_dispatch("s-other", WORKFLOW_CALL).as_deref(),
        Some("c")
    );
}

// Given workflow ids long enough to leave little room for their base, and a pair where one id
//   is written like the other's digest-suffixed name
// When their names are derived
// Then no name overflows the wire limit and the two stay distinct whichever is named first
#[test]
fn pinned_names_survive_the_longest_ids_and_look_alikes() {
    let long = "x".repeat(200);
    let name = pinned_name(&long, &BTreeSet::new());
    assert!(name.len() <= MAX_NAME, "{name}");
    let changed = pinned_name("pay invoice", &BTreeSet::new());
    let crafted = changed.strip_prefix(PINNED_PREFIX).unwrap().to_owned();
    assert!(needs_no_change(&crafted));
    let mut taken = BTreeSet::new();
    let plain = pinned_name(&crafted, &taken);
    taken.insert(plain.clone());
    let other = pinned_name("pay invoice", &taken);
    assert_ne!(plain, other);
}
