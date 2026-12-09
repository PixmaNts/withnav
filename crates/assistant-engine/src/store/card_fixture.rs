//! Test-only card fixture: the real card schema with its parent rows, and a sample card.

use crate::cards::{NewCard, Subject};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Card schema and its parents, one run and one proposed change.
pub(crate) fn seed(writer: &rusqlite::Connection) {
    for sql in [
        include_str!("migrations/event_workflow_run.sql"),
        include_str!("migrations/definition_grant_settings.sql"),
        include_str!("migrations/card.sql"),
    ] {
        writer.execute_batch(sql).unwrap();
    }
    writer
        .execute_batch(
            "INSERT INTO definition_version VALUES ('workflow', 'wf', 1, 'fixture', '{}');
             INSERT INTO workflow (id, mode, state, active_version) VALUES ('wf', 'parallel', 'enabled', 1);
             INSERT INTO run (id, workflow_id, definition_version, state, admission_sequence, remaining_allowance_ms)
             VALUES ('run', 'wf', 1, 'waiting', 1, 180000);
             INSERT INTO definition_change VALUES ('change', 'workflow', 'wf', 1, 'hash', '{}');",
        )
        .unwrap();
}

/// 2026-12-09 10:00 in Paris (UTC+1), outside quiet hours.
pub(crate) fn morning() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_796_806_800)
}

pub(crate) fn step_card(id: &str, request: &str) -> NewCard {
    NewCard {
        id: id.into(),
        request_id: request.into(),
        subject: Subject::Step {
            run_id: "run".into(),
            node_id: "confirm".into(),
            iteration: 0,
        },
        request: serde_json::json!({"shown": "Pay EDF 82.00 EUR?"}),
        options: vec!["pay".into(), "later".into()],
        urgent: false,
    }
}
