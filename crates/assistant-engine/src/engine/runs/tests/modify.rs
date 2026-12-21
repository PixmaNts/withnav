//! Modifying an active workflow: a new version replaces the active one when approved, new events
//! use it, and a run already pinned to the old version keeps that version to its end.

use super::branch::fresh;
use super::*;

fn note_workflow(title: &str) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": "change", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {},
        "steps": [{"id": "make", "task": {"create": {
            "assignee": "owner", "title": title, "category": "notes", "data": {}
        }}}]
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_version_replaces_the_active_one_while_a_queued_run_keeps_its_pinned_version() {
    let (_dir, clock, engine) = fresh();
    propose(&engine, &note_workflow("'v1'"), true).await;
    // A note admitted while version 1 is active, before any drain pins its run to version 1.
    let bytes =
        crate::notes::event("change", "queued", "note", None, "2026-12-09T09:00:00Z").unwrap();
    engine
        .store
        .admit_owner_note(
            ParsedEvent::parse(&bytes).unwrap(),
            "change".into(),
            Arc::new(clock.clone()),
        )
        .await
        .unwrap();

    let modified = note_workflow("'v2'");
    let Proposal::Proposed { card, version, .. } = engine
        .propose_workflow(serde_json::to_vec(&modified).unwrap())
        .await
        .unwrap()
    else {
        panic!("the modification is refused");
    };
    assert_eq!(version, 2);
    assert!(
        matches!(
            engine
                .answer_card(&card.id, &card.binding, "approve", Surface::Web)
                .await
                .unwrap(),
            crate::CardAnswered::Answered(_)
        ),
        "the modification is not approved"
    );

    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let old_run = engine
        .runs(&RunQuery::default())
        .unwrap()
        .items
        .into_iter()
        .find(|run| run.definition_version == Some(1))
        .expect("the queued run pinned to version 1 exists");
    assert_eq!(old_run.state, "succeeded");

    let _ = engine
        .run_owner_note("change", "after", "note", None)
        .await
        .unwrap();
    let mut titles: Vec<String> = engine
        .tasks(&TaskQuery::default())
        .unwrap()
        .items
        .into_iter()
        .map(|task| task.title)
        .collect();
    titles.sort();
    assert_eq!(titles, ["v1", "v2"]);
    assert_eq!(
        engine
            .workflow("change")
            .unwrap()
            .unwrap()
            .item
            .active_version,
        Some(2)
    );
}

// Given a workflow approved at version 1 and modified to version 2, and a note admitted while
//   version 2 is active but not yet run
// When version 1 is proposed again and approved as version 3
// Then the queued run stays pinned to version 2 and creates version 2's task, a note sent after
//   the approval runs version 3 and creates version 1's task, and the history lists the four
//   numbers with version 3 active
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rollback_activates_the_old_content_while_a_queued_run_keeps_its_pinned_version() {
    let (_dir, clock, engine) = fresh();
    propose(&engine, &note_workflow("'v1'"), true).await;
    propose(&engine, &note_workflow("'v2'"), true).await;
    let bytes =
        crate::notes::event("change", "queued", "note", None, "2026-12-09T09:00:00Z").unwrap();
    engine
        .store
        .admit_owner_note(
            ParsedEvent::parse(&bytes).unwrap(),
            "change".into(),
            Arc::new(clock.clone()),
        )
        .await
        .unwrap();

    let Proposal::Proposed { card, version, .. } =
        engine.propose_workflow_rollback("change", 1).await.unwrap()
    else {
        panic!("the rollback is refused");
    };
    assert_eq!(version, 3);
    assert!(matches!(
        engine
            .answer_card(&card.id, &card.binding, "approve", Surface::Web)
            .await
            .unwrap(),
        crate::CardAnswered::Answered(_)
    ));

    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let old_run = engine
        .runs(&RunQuery::default())
        .unwrap()
        .items
        .into_iter()
        .next()
        .expect("the queued run exists");
    assert_eq!(
        (old_run.definition_version, old_run.state.as_str()),
        (Some(2), "succeeded")
    );
    let _ = engine
        .run_owner_note("change", "after", "note", None)
        .await
        .unwrap();
    let mut titles: Vec<String> = engine
        .tasks(&TaskQuery::default())
        .unwrap()
        .items
        .into_iter()
        .map(|task| task.title)
        .collect();
    titles.sort();
    assert_eq!(titles, ["v1", "v2"]);
    let versions = engine.workflow_versions("change").unwrap().unwrap();
    assert_eq!(
        versions
            .iter()
            .map(|v| (v.version, v.active))
            .collect::<Vec<_>>(),
        [(3, true), (2, false), (1, false)]
    );
}
