use assistant::domain::*;
use serde_json::json;
use std::sync::{Arc, Barrier};

fn setup(store: &mut DomainStore) {
    store
        .insert_persona(
            &Persona {
                id: "budget".into(),
                name: "Budget".into(),
                role: "Bills".into(),
                topic: "Budget".into(),
                may: vec![],
                asks_first: vec![],
            },
            0,
        )
        .unwrap();
    store
        .insert_item(
            &WorkItem {
                id: "bill".into(),
                title: "Invoice".into(),
                kind: Some("bill".into()),
                status: "open".into(),
                persona_id: "budget".into(),
                next_actor: "owner".into(),
                waiting_for: "Payment".into(),
                why: "Due".into(),
                due_at: Some(100),
                facts: json!({"amount":42}),
                workflow_id: None,
                created_at: 0,
            },
            0,
        )
        .unwrap();
}
fn decision(id: &str) -> Decision {
    Decision {
        id: id.into(),
        item_id: "bill".into(),
        persona_id: "budget".into(),
        kind: "question".into(),
        title: "Paid?".into(),
        context: "Invoice".into(),
        evidence_refs: vec![],
        options: vec!["yes".into(), "no".into()],
        status: DecisionStatus::Pending,
        answer: None,
        answered_via: None,
        answered_at: None,
        withdrawn_reason: None,
        withdrawn_at: None,
        closed_at: None,
        created_at: 0,
    }
}
fn reminder(id: &str, due_at: i64) -> Reminder {
    Reminder {
        id: id.into(),
        item_id: "bill".into(),
        due_at,
        status: ReminderStatus::Pending,
        message: "Pay".into(),
        fired_at: None,
    }
}

#[test]
fn answer_is_atomic_across_connections_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("work.db");
    let mut store = DomainStore::open(&path).unwrap();
    setup(&mut store);
    store.insert_decision(&decision("d"), 1).unwrap();
    assert!(matches!(
        store.answer_decision("d", "invalid", "web", 2),
        Err(Error::Invalid(_))
    ));
    drop(store);
    let barrier = Arc::new(Barrier::new(2));
    let threads: Vec<_> = ["web", "telegram"]
        .into_iter()
        .map(|via| {
            let path = path.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let mut s = DomainStore::open(&path).unwrap();
                barrier.wait();
                s.answer_decision("d", "yes", via, 3)
            })
        })
        .collect();
    let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| matches!(r, Err(Error::Stale(_))))
            .count(),
        1
    );
    let store = DomainStore::open(&path).unwrap();
    let d = store.decision("d").unwrap().unwrap();
    assert_eq!(d.status, DecisionStatus::Answered);
    assert_eq!(d.answer.as_deref(), Some("yes"));
    assert!(d.answered_via.is_some());
    let events = store.after(0).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "decision.answered")
            .count(),
        1
    );
    assert_eq!(store.after(events[1].seq).unwrap(), events[2..]);
}

#[test]
fn withdrawal_late_evidence_undo_and_reminders() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("work.db");
    let mut s = DomainStore::open(&path).unwrap();
    setup(&mut s);
    s.insert_decision(&decision("d"), 1).unwrap();
    s.withdraw_decision("d", "Recovered", 2).unwrap();
    assert!(matches!(
        s.answer_decision("d", "yes", "web", 3),
        Err(Error::Stale(_))
    ));
    assert_eq!(
        s.decision("d")
            .unwrap()
            .unwrap()
            .withdrawn_reason
            .as_deref(),
        Some("Recovered")
    );
    s.insert_reminder(&reminder("r", 20_000), 3).unwrap();
    let token = s.complete_item("bill", "paid", 4).unwrap();
    assert_eq!(s.reminders().unwrap()[0].status, ReminderStatus::Cancelled);
    s.undo(&token.id, 5).unwrap();
    assert_eq!(s.item("bill").unwrap().unwrap().status, "open");
    assert_eq!(s.reminders().unwrap()[0].status, ReminderStatus::Pending);
    assert!(matches!(s.undo(&token.id, 6), Err(Error::Stale(_))));
    let token = s.complete_item("bill", "paid", 7).unwrap();
    s.add_evidence(
        &Evidence {
            id: "receipt".into(),
            item_id: "bill".into(),
            kind: "mail".into(),
            label: "Receipt".into(),
            reference: "receipt.pdf".into(),
            at: 8,
        },
        8,
    )
    .unwrap();
    assert!(matches!(s.undo(&token.id, 9), Err(Error::Stale(_))));
    assert_eq!(s.detail("bill").unwrap().evidence.len(), 1);
    assert_eq!(s.item("bill").unwrap().unwrap().status, "paid");
    assert!(
        s.activities()
            .unwrap()
            .iter()
            .any(|a| a.description == "Evidence attached" && a.item_id.as_deref() == Some("bill"))
    );
    assert!(s.fire_due(30_000).unwrap().is_empty());
    drop(s);
    let s = DomainStore::open(&path).unwrap();
    assert_eq!(s.item("bill").unwrap().unwrap().status, "paid");
}

#[test]
fn expiration_and_timers_are_once_only_and_keep_watch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("work.db");
    let mut s = DomainStore::open(&path).unwrap();
    setup(&mut s);
    let offer = Suggestion {
        id: "offer".into(),
        item_id: "bill".into(),
        title: "Offer".into(),
        context: "Price".into(),
        expires_at: 100,
        status: SuggestionStatus::Active,
        closed_at: None,
        created_at: 0,
    };
    s.insert_suggestion(&offer, 1).unwrap();
    let token = s.hide_suggestion("offer", 2).unwrap();
    s.undo(&token.id, 3).unwrap();
    s.insert_reminder(&reminder("r", 100), 3).unwrap();
    assert_eq!(s.fire_due(100).unwrap().len(), 1);
    assert!(s.fire_due(101).unwrap().is_empty());
    assert_eq!(
        s.suggestions().unwrap()[0].status,
        SuggestionStatus::Expired
    );
    assert!(
        s.activities()
            .unwrap()
            .iter()
            .any(|a| a.description == "Suggestion expired; watch continues" && a.routine)
    );
    assert_eq!(s.item("bill").unwrap().unwrap().status, "open");
    let events = s.after(0).unwrap();
    assert_eq!(
        events.iter().filter(|e| e.kind == "reminder.fired").count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "suggestion.expired")
            .count(),
        1
    );
    let token = s.complete_item("bill", "done", 200).unwrap();
    assert!(matches!(s.undo(&token.id, 10_200), Err(Error::UndoExpired)));
}

#[test]
fn expired_or_stale_undo_never_restores_a_suggestion_or_due_reminder() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = DomainStore::open(&dir.path().join("work.db")).unwrap();
    setup(&mut s);
    let suggestion = Suggestion {
        id: "offer".into(),
        item_id: "bill".into(),
        title: "Offer".into(),
        context: "Price".into(),
        expires_at: 50,
        status: SuggestionStatus::Active,
        closed_at: None,
        created_at: 0,
    };
    s.insert_suggestion(&suggestion, 1).unwrap();
    let token = s.hide_suggestion("offer", 2).unwrap();
    assert!(matches!(s.undo(&token.id, 50), Err(Error::Stale(_))));
    s.insert_reminder(&reminder("r", 100), 3).unwrap();
    let token = s.complete_item("bill", "done", 4).unwrap();
    assert!(matches!(s.undo(&token.id, 100), Err(Error::Stale(_))));
    assert_eq!(s.item("bill").unwrap().unwrap().status, "done");
}

#[test]
fn two_connections_claim_a_reminder_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("work.db");
    let mut s = DomainStore::open(&path).unwrap();
    setup(&mut s);
    s.insert_reminder(&reminder("r", 100), 3).unwrap();
    drop(s);
    let barrier = Arc::new(Barrier::new(2));
    let threads: Vec<_> = (0..2)
        .map(|_| {
            let path = path.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let mut s = DomainStore::open(&path).unwrap();
                barrier.wait();
                s.fire_due(100).unwrap()
            })
        })
        .collect();
    assert_eq!(
        threads
            .into_iter()
            .map(|t| t.join().unwrap().len())
            .sum::<usize>(),
        1
    );
}

#[test]
fn legacy_data_survives_and_permission_grant_is_required() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("work.db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE digest(routine TEXT, day TEXT, body TEXT); INSERT INTO digest VALUES('daily','today','kept'); CREATE TABLE source_health(source TEXT PRIMARY KEY,status TEXT NOT NULL,checked_at TEXT NOT NULL,last_ok_at TEXT,error TEXT); INSERT INTO source_health VALUES('mail','unchecked','later','earlier','offline');").unwrap();
    drop(conn);
    let mut s = DomainStore::open(&path).unwrap();
    setup(&mut s);
    assert_eq!(
        s.health().unwrap()[0].last_ok_at.as_deref(),
        Some("earlier")
    );
    s.insert_workflow(
        &Workflow {
            id: "w".into(),
            name: "Bills".into(),
            persona_id: "budget".into(),
            status: "active".into(),
            current_version: None,
            problem: None,
        },
        1,
    )
    .unwrap();
    let mut version = WorkflowVersion {
        id: "v1".into(),
        workflow_id: "w".into(),
        version: 1,
        definition: json!({"steps":[]}),
        definition_text: Some("steps = []".into()),
        diff: "+permission".into(),
        test_cases: json!([]),
        permission_delta: vec!["trash".into()],
        permissions: Some(vec!["trash".into()]),
        granted: false,
        created_at: 2,
    };
    assert!(matches!(
        s.activate_workflow_version(&version, 2),
        Err(Error::Invalid(_))
    ));
    version.granted = true;
    s.activate_workflow_version(&version, 3).unwrap();
    assert_eq!(s.workflow_versions("w").unwrap(), vec![version]);
    assert_eq!(s.workflows().unwrap()[0].current_version, Some(1));
    let conn = rusqlite::Connection::open(&path).unwrap();
    let body: String = conn
        .query_row("SELECT body FROM digest", [], |r| r.get(0))
        .unwrap();
    assert_eq!(body, "kept");
}

#[test]
fn new_fields_round_trip_and_old_documents_deserialize() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("work.db");
    let mut s = DomainStore::open(&path).unwrap();
    setup(&mut s);
    let evidence = Evidence {
        id: "e".into(),
        item_id: "bill".into(),
        kind: "pdf".into(),
        label: "Invoice".into(),
        reference: "invoice.pdf".into(),
        at: 1,
    };
    s.add_evidence(&evidence, 1).unwrap();
    let mut d = decision("d");
    d.evidence_refs.push(evidence.id.clone());
    s.insert_decision(&d, 2).unwrap();
    let mut bad = decision("bad");
    bad.evidence_refs.push("missing".into());
    assert!(matches!(
        s.insert_decision(&bad, 2),
        Err(Error::NotFound { .. })
    ));
    let mut other = s.item("bill").unwrap().unwrap();
    other.id = "other".into();
    s.insert_item(&other, 3).unwrap();
    let mut wrong = decision("wrong");
    wrong.item_id = other.id;
    wrong.evidence_refs.push("e".into());
    assert!(matches!(
        s.insert_decision(&wrong, 3),
        Err(Error::Invalid(_))
    ));
    s.add_activity(
        &Activity {
            id: "routine".into(),
            item_id: None,
            persona_id: None,
            description: "Backup checked".into(),
            routine: true,
            at: 3,
        },
        3,
    )
    .unwrap();
    s.add_activity(
        &Activity {
            id: "item".into(),
            item_id: Some("bill".into()),
            persona_id: None,
            description: "Paid".into(),
            routine: false,
            at: 4,
        },
        4,
    )
    .unwrap();
    let mut old_item = serde_json::to_value(s.item("bill").unwrap().unwrap()).unwrap();
    old_item.as_object_mut().unwrap().remove("kind");
    assert_eq!(
        serde_json::from_value::<WorkItem>(old_item).unwrap().kind,
        None
    );
    let mut old_decision = serde_json::to_value(&d).unwrap();
    old_decision
        .as_object_mut()
        .unwrap()
        .remove("evidence_refs");
    assert!(
        serde_json::from_value::<Decision>(old_decision)
            .unwrap()
            .evidence_refs
            .is_empty()
    );
    drop(s);
    let s = DomainStore::open(&path).unwrap();
    assert_eq!(
        s.detail("bill").unwrap().decisions[0].evidence_refs,
        vec!["e"]
    );
    assert_eq!(
        s.item("bill").unwrap().unwrap().kind.as_deref(),
        Some("bill")
    );
    let activities = s.activities().unwrap();
    assert!(
        activities
            .iter()
            .any(|activity| activity.routine && activity.item_id.is_none())
    );
    assert!(
        activities
            .iter()
            .any(|activity| !activity.routine && activity.item_id.as_deref() == Some("bill"))
    );
}

#[test]
fn versions_and_runs_preserve_fields_and_validate_relationships() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("work.db");
    let mut s = DomainStore::open(&path).unwrap();
    setup(&mut s);
    s.insert_workflow(
        &Workflow {
            id: "w".into(),
            name: "Bills".into(),
            persona_id: "budget".into(),
            status: "active".into(),
            current_version: None,
            problem: None,
        },
        1,
    )
    .unwrap();
    let mut v = WorkflowVersion {
        id: "v1".into(),
        workflow_id: "w".into(),
        version: 1,
        definition: json!({"steps":[]}),
        definition_text: Some("steps = []".into()),
        diff: "".into(),
        test_cases: json!([]),
        permissions: Some(vec!["read".into()]),
        permission_delta: vec![],
        granted: false,
        created_at: 2,
    };
    let mut missing_text = v.clone();
    missing_text.definition_text = None;
    assert!(matches!(
        s.activate_workflow_version(&missing_text, 2),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        s.activate_workflow_version(&v, 2),
        Err(Error::Invalid(_))
    ));
    v.permission_delta.push("read".into());
    v.granted = true;
    s.activate_workflow_version(&v, 2).unwrap();
    let mut v2 = v.clone();
    v2.id = "v2".into();
    v2.version = 2;
    v2.granted = false;
    v2.permission_delta.clear();
    s.activate_workflow_version(&v2, 3).unwrap();
    let mut old_version = serde_json::to_value(&v).unwrap();
    old_version
        .as_object_mut()
        .unwrap()
        .remove("definition_text");
    old_version.as_object_mut().unwrap().remove("permissions");
    let old_version: WorkflowVersion = serde_json::from_value(old_version).unwrap();
    assert!(old_version.definition_text.is_none() && old_version.permissions.is_none());
    let mut run = WorkflowRun {
        id: "run".into(),
        workflow_id: "w".into(),
        version: 2,
        status: "running".into(),
        path: json!([]),
        item_id: Some("bill".into()),
        created_item_id: Some("bill".into()),
        changed_item_id: Some("missing".into()),
        started_at: 3,
        finished_at: None,
    };
    assert!(matches!(s.insert_run(&run, 3), Err(Error::NotFound { .. })));
    run.changed_item_id = Some("bill".into());
    s.insert_run(&run, 3).unwrap();
    let mut changed = run.clone();
    changed.version = 1;
    assert!(matches!(s.update_run(&changed, 4), Err(Error::Stale(_))));
    changed = run.clone();
    changed.created_item_id = None;
    assert!(matches!(s.update_run(&changed, 4), Err(Error::Stale(_))));
    changed = run.clone();
    changed.status = "done".into();
    changed.finished_at = Some(5);
    s.update_run(&changed, 5).unwrap();
    let mut old_run = serde_json::to_value(&run).unwrap();
    old_run.as_object_mut().unwrap().remove("created_item_id");
    old_run.as_object_mut().unwrap().remove("changed_item_id");
    let old_run: WorkflowRun = serde_json::from_value(old_run).unwrap();
    assert!(old_run.created_item_id.is_none() && old_run.changed_item_id.is_none());
    drop(s);
    let s = DomainStore::open(&path).unwrap();
    assert_eq!(s.workflow_versions("w").unwrap(), vec![v, v2]);
    assert_eq!(s.runs("w").unwrap(), vec![changed]);
}

#[test]
fn legacy_version_with_unknown_permissions_requires_grant_for_full_set() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("work.db");
    let mut s = DomainStore::open(&path).unwrap();
    setup(&mut s);
    s.insert_workflow(
        &Workflow {
            id: "w".into(),
            name: "Bills".into(),
            persona_id: "budget".into(),
            status: "active".into(),
            current_version: None,
            problem: None,
        },
        1,
    )
    .unwrap();
    let mut v = WorkflowVersion {
        id: "v1".into(),
        workflow_id: "w".into(),
        version: 1,
        definition: json!({}),
        definition_text: Some("x = 1".into()),
        diff: "".into(),
        test_cases: json!([]),
        permission_delta: vec!["read".into()],
        permissions: Some(vec!["read".into()]),
        granted: true,
        created_at: 1,
    };
    s.activate_workflow_version(&v, 1).unwrap();
    drop(s);
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute("UPDATE assistant_domain_entities SET body=json_remove(body,'$.permissions','$.definition_text') WHERE kind='workflow_version' AND id='v1'", []).unwrap();
    drop(conn);
    let mut s = DomainStore::open(&path).unwrap();
    assert!(s.workflow_versions("w").unwrap()[0].permissions.is_none());
    v.id = "v2".into();
    v.version = 2;
    v.permission_delta.clear();
    v.granted = false;
    assert!(matches!(
        s.activate_workflow_version(&v, 2),
        Err(Error::Invalid(_))
    ));
    v.permission_delta.push("read".into());
    v.granted = true;
    s.activate_workflow_version(&v, 3).unwrap();
}

fn offer(id: &str, expires_at: i64) -> Suggestion {
    Suggestion {
        id: id.into(),
        item_id: "bill".into(),
        title: "Offer".into(),
        context: "Price".into(),
        expires_at,
        status: SuggestionStatus::Active,
        closed_at: None,
        created_at: 0,
    }
}

#[test]
fn closing_times_survive_restart_and_bound_the_recent_window() {
    const DAY: i64 = 86_400_000;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("work.db");
    let mut s = DomainStore::open(&path).unwrap();
    setup(&mut s);
    let mut stored = decision("stored");
    stored.closed_at = Some(1);
    assert!(matches!(
        s.insert_decision(&stored, 1),
        Err(Error::Invalid(_))
    ));
    let mut closed = offer("closed", 10 * DAY);
    closed.closed_at = Some(1);
    assert!(matches!(
        s.insert_suggestion(&closed, 1),
        Err(Error::Invalid(_))
    ));
    for id in ["answered", "withdrawn", "pending"] {
        s.insert_decision(&decision(id), 1).unwrap();
    }
    s.answer_decision("answered", "yes", "web", 2 * DAY)
        .unwrap();
    let withdrawn = s.withdraw_decision("withdrawn", "Moot", 3 * DAY).unwrap();
    assert_eq!(withdrawn.withdrawn_at, Some(3 * DAY));
    assert_eq!(withdrawn.closed_at, Some(3 * DAY));
    s.insert_suggestion(&offer("hidden", 10 * DAY), 1).unwrap();
    s.insert_suggestion(&offer("expired", 4 * DAY), 1).unwrap();
    s.insert_suggestion(&offer("late", 5 * DAY), 1).unwrap();
    s.insert_suggestion(&offer("active", 20 * DAY), 1).unwrap();
    s.hide_suggestion("hidden", 2 * DAY).unwrap();
    // The pass runs after the deadline; the record keeps the deadline as its closing time.
    s.fire_due(4 * DAY + 5).unwrap();
    drop(s);

    let s = DomainStore::open(&path).unwrap();
    let answered = s.decision("answered").unwrap().unwrap();
    assert_eq!(answered.closed_at, Some(2 * DAY));
    assert_eq!(answered.withdrawn_at, None);
    let suggestions = s.suggestions().unwrap();
    let closed_at = |id: &str| suggestions.iter().find(|x| x.id == id).unwrap().closed_at;
    assert_eq!(closed_at("hidden"), Some(2 * DAY));
    assert_eq!(closed_at("expired"), Some(4 * DAY));
    assert_eq!(closed_at("active"), None);
    for (kind, at, closed_at) in [
        ("decision.answered", 2 * DAY, 2 * DAY),
        ("decision.withdrawn", 3 * DAY, 3 * DAY),
        ("suggestion.expired", 4 * DAY + 5, 4 * DAY),
    ] {
        let event = s
            .after(0)
            .unwrap()
            .into_iter()
            .find(|e| e.kind == kind)
            .unwrap();
        assert_eq!(event.at, at);
        assert_eq!(event.data["closed_at"], closed_at);
    }

    let decisions = |now| -> Vec<String> {
        s.recent_decisions(now)
            .unwrap()
            .into_iter()
            .map(|d| d.id)
            .collect()
    };
    assert_eq!(decisions(9 * DAY), ["answered", "withdrawn", "pending"]);
    assert_eq!(decisions(9 * DAY + 1), ["withdrawn", "pending"]);
    assert_eq!(decisions(10 * DAY + 1), ["pending"]);
    let suggestions = |now| -> Vec<String> {
        s.recent_suggestions(now)
            .unwrap()
            .into_iter()
            .map(|x| x.id)
            .collect()
    };
    // "late" is past its deadline but not yet expired by a pass: it closed at its deadline.
    assert_eq!(
        suggestions(5 * DAY),
        ["hidden", "expired", "late", "active"]
    );
    assert_eq!(suggestions(7 * DAY + 1), ["late", "active"]);
    assert_eq!(suggestions(8 * DAY + 1), ["active"]);
    // Nothing leaves the full lists.
    assert_eq!(s.decisions().unwrap().len(), 3);
    assert_eq!(s.suggestions().unwrap().len(), 4);
}

#[test]
fn records_without_closing_times_read_them_from_their_events() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("work.db");
    let mut s = DomainStore::open(&path).unwrap();
    setup(&mut s);
    s.insert_decision(&decision("withdrawn"), 1).unwrap();
    s.insert_decision(&decision("answered"), 1).unwrap();
    s.withdraw_decision("withdrawn", "Moot", 7).unwrap();
    s.answer_decision("answered", "no", "telegram", 8).unwrap();
    s.insert_suggestion(&offer("hidden", 1_000), 1).unwrap();
    s.insert_suggestion(&offer("expired", 50), 1).unwrap();
    let token = s.hide_suggestion("hidden", 3).unwrap();
    s.undo(&token.id, 4).unwrap();
    s.hide_suggestion("hidden", 9).unwrap();
    s.fire_due(60).unwrap();
    let events = s.latest_sequence().unwrap();
    drop(s);
    // Bodies as written before the closing times were stored.
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE assistant_domain_entities SET body=json_remove(body,'$.withdrawn_at','$.closed_at')
         WHERE kind IN ('decision','suggestion')",
        [],
    )
    .unwrap();
    drop(conn);

    let s = DomainStore::open(&path).unwrap();
    let withdrawn = s.decision("withdrawn").unwrap().unwrap();
    assert_eq!(
        (withdrawn.withdrawn_at, withdrawn.closed_at),
        (Some(7), Some(7))
    );
    let answered = s.decision("answered").unwrap().unwrap();
    assert_eq!((answered.withdrawn_at, answered.closed_at), (None, Some(8)));
    let detail = s.detail("bill").unwrap();
    let closed_at = |id: &str| {
        detail
            .suggestions
            .iter()
            .find(|x| x.id == id)
            .unwrap()
            .closed_at
    };
    assert_eq!(closed_at("hidden"), Some(9));
    assert_eq!(closed_at("expired"), Some(50));
    assert_eq!(
        detail
            .decisions
            .iter()
            .filter(|d| d.closed_at.is_some())
            .count(),
        2
    );
    // Reading never rewrites records or adds events.
    assert_eq!(s.latest_sequence().unwrap(), events);
    let conn = rusqlite::Connection::open(&path).unwrap();
    let filled: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM assistant_domain_entities WHERE json_extract(body,'$.closed_at') IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(filled, 0);
}
