//! Workflows woken at each occurrence of a recurring schedule, with the occurrences read from
//! the receipts the database holds.

use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::branch::{fresh, reopen};
use super::*;

/// A workflow `id` of Budget's, woken by `expression` in `timezone` with the policy `catch_up`
/// (the default when `None`), that records that it ran.
fn cron_workflow(id: &str, expression: &str, timezone: &str, catch_up: Option<&str>) -> Value {
    let mut subscription = json!({
        "event": "clock.cron@1", "expression": expression, "timezone": timezone
    });
    if let Some(policy) = catch_up {
        subscription["catch_up"] = json!(policy);
    }
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [subscription], "limits": {"allowance_s": 60},
        "outputs": {"seen": {"type": "boolean"}},
        "steps": [{"id": "seen", "output": {"seen": "True"}}]
    })
}

fn at(utc: &str) -> SystemTime {
    OffsetDateTime::parse(utc, &Rfc3339).unwrap().into()
}

/// An engine whose clock stands at `utc`.
fn engine_at(utc: &str) -> (tempfile::TempDir, ControlledClock, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(at(utc));
    let engine = open(&dir.path().join("engine.db"), &clock);
    (dir, clock, engine)
}

fn text(engine: &Engine, sql: &'static str) -> String {
    engine.store.text_for_test(sql).unwrap_or_default()
}

/// The occurrences admitted for `workflow`'s version 1, as `2026-12-09T09:05:00Z` in order.
fn occurrences(engine: &Engine, workflow: &str) -> Vec<String> {
    let prefix = format!("cron:{workflow}:1:");
    let sql = format!(
        "SELECT COALESCE(group_concat(substr(event_id, {}), ' '), '') FROM (
           SELECT event_id FROM event WHERE source_id='clock' AND event_id LIKE '{prefix}%'
           ORDER BY event_id)",
        prefix.len() + 1
    );
    engine
        .store
        .text_for_test(Box::leak(sql.into_boxed_str()))
        .unwrap_or_default()
        .split(' ')
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect()
}

fn cron_of(engine: &Engine, id: &str) -> bosco_core::api::web::CronTrigger {
    engine.workflow(id).unwrap().unwrap().item.cron.unwrap()
}

fn runs_of(engine: &Engine, workflow: &str) -> Vec<(String, String)> {
    let query = RunQuery {
        workflow: Some(workflow.into()),
        limit: Some(100),
        ..RunQuery::default()
    };
    engine
        .runs(&query)
        .unwrap()
        .items
        .into_iter()
        .map(|r| (r.id, r.state))
        .collect()
}

async fn approved(engine: &Engine, workflow: &Value) {
    propose(engine, workflow, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_conditions_keep_the_approved_cron_zone() {
    let (_dir, clock, engine) = engine_at("2026-12-09T12:00:00Z");
    let mut workflow = cron_workflow("zone", "0 14 * * *", "Europe/Paris", None);
    workflow["steps"][0]["output"]["seen"] = json!("dates.hour(now) == 14");
    approved(&engine, &workflow).await;
    engine.set_owner_zone("America/Montreal").await.unwrap();
    clock.advance(Duration::from_secs(3600));
    engine.wake_due_clocks().await.unwrap();
    let runs = runs_of(&engine, "zone");
    assert_eq!(runs.len(), 1);
    let detail = engine.run(&runs[0].0).unwrap().unwrap();
    assert_eq!(detail.outputs[0].value, json!(true));
}

/// Wakes the schedules every `step` for `count` steps.
async fn wake_every(engine: &Engine, clock: &ControlledClock, step: Duration, count: u32) {
    for _ in 0..count {
        clock.advance(step);
        engine.wake_due_clocks().await.unwrap();
    }
}

async fn refused(engine: &Engine, workflow: &Value) -> Vec<bosco_core::api::web::Diagnostic> {
    match engine
        .propose_workflow(serde_json::to_vec(workflow).unwrap())
        .await
        .unwrap()
    {
        Proposal::Invalid(errors) => errors,
        other => panic!("accepted: {other:?}"),
    }
}

// Given a workflow every five minutes, one every hour and one every day at 14:00 Paris,
//   approved at 09:00 UTC in winter
// When the clock is woken every five minutes for six hours
// Then each runs at exactly its instants, on its approved version, as often as it should
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_three_common_schedules_run_at_their_instants() {
    let (_dir, clock, engine) = engine_at("2026-12-09T09:00:00Z");
    approved(
        &engine,
        &cron_workflow("cinq", "*/5 * * * *", "Europe/Paris", None),
    )
    .await;
    approved(
        &engine,
        &cron_workflow("heure", "0 * * * *", "Europe/Paris", None),
    )
    .await;
    approved(
        &engine,
        &cron_workflow("jour", "0 14 * * *", "Europe/Paris", None),
    )
    .await;
    assert_eq!(cron_of(&engine, "cinq").schedule, "toutes les 5 minutes");
    assert_eq!(cron_of(&engine, "heure").schedule, "chaque heure");
    assert_eq!(cron_of(&engine, "jour").schedule, "chaque jour à 14:00");
    assert_eq!(
        cron_of(&engine, "cinq").next.as_deref(),
        Some("2026-12-09T09:05:00Z")
    );
    assert_eq!(
        cron_of(&engine, "jour").next.as_deref(),
        Some("2026-12-09T13:00:00Z")
    );
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 0);

    wake_every(&engine, &clock, Duration::from_secs(300), 72).await;

    let five = occurrences(&engine, "cinq");
    assert_eq!(five.len(), 72);
    assert_eq!(five[0], "2026-12-09T09:05:00Z");
    assert_eq!(five[71], "2026-12-09T15:00:00Z");
    assert_eq!(
        occurrences(&engine, "heure"),
        [
            "2026-12-09T10:00:00Z",
            "2026-12-09T11:00:00Z",
            "2026-12-09T12:00:00Z",
            "2026-12-09T13:00:00Z",
            "2026-12-09T14:00:00Z",
            "2026-12-09T15:00:00Z"
        ]
    );
    assert_eq!(occurrences(&engine, "jour"), ["2026-12-09T13:00:00Z"]);
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM run WHERE state='succeeded'"
        ),
        "79"
    );
    let runs = runs_of(&engine, "jour");
    assert_eq!(runs.len(), 1);
    let detail = engine.run(&runs[0].0).unwrap().unwrap();
    assert_eq!(detail.item.event_kind.as_deref(), Some("clock.cron@1"));
    assert_eq!(
        detail.item.occurred_at.as_deref(),
        Some("2026-12-09T13:00:00Z")
    );
    assert_eq!(detail.item.definition_version, Some(1));
    let view = cron_of(&engine, "jour");
    assert_eq!(view.last.as_deref(), Some("2026-12-09T13:00:00Z"));
    assert_eq!(view.last_run_id.as_deref(), Some(runs[0].0.as_str()));
    assert_eq!(view.last_run_state.as_deref(), Some("succeeded"));
    assert_eq!(view.next.as_deref(), Some("2026-12-10T13:00:00Z"));
    assert_eq!(view.state, "scheduled");
    assert_eq!(view.catch_up, "once");
    assert_eq!(view.timezone, "Europe/Paris");
}

// Given an hourly and a daily 02:30 workflow in Paris, approved two days before a change of
//   time, the clock woken every hour
// When it crosses the March change (02:00 becomes 03:00), then the October one (03:00 becomes
//   02:00)
// Then the hourly workflow runs at every real hour, none skipped and none twice; the 02:30 that
//   does not exist runs once at the change, and the 02:30 that exists twice runs once, at the
//   first
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_changes_of_time_skip_and_repeat_no_occurrence() {
    for (start, hours, night) in [
        (
            "2026-03-28T00:00:00Z",
            vec![
                "2026-03-28T01:30:00Z",
                "2026-03-29T01:00:00Z",
                "2026-03-30T00:30:00Z",
            ],
            "gap",
        ),
        (
            "2026-10-24T00:00:00Z",
            vec![
                "2026-10-24T00:30:00Z",
                "2026-10-25T00:30:00Z",
                "2026-10-26T01:30:00Z",
            ],
            "overlap",
        ),
    ] {
        let (_dir, clock, engine) = engine_at(start);
        approved(
            &engine,
            &cron_workflow("heure", "0 * * * *", "Europe/Paris", None),
        )
        .await;
        approved(
            &engine,
            &cron_workflow("nuit", "30 2 * * *", "Europe/Paris", None),
        )
        .await;
        wake_every(&engine, &clock, Duration::from_secs(1800), 100).await;

        let first = OffsetDateTime::parse(start, &Rfc3339).unwrap();
        let expected: Vec<String> = (1..=50)
            .map(|hour| {
                (first + time::Duration::hours(hour))
                    .format(&Rfc3339)
                    .unwrap()
            })
            .collect();
        assert_eq!(occurrences(&engine, "heure"), expected, "hourly, {night}");
        assert_eq!(occurrences(&engine, "nuit"), hours, "02:30, {night}");
        assert_eq!(
            text(
                &engine,
                "SELECT CAST(COUNT(*) AS TEXT) FROM run WHERE state<>'succeeded'"
            ),
            "0"
        );
    }
}

// Given a workflow every five minutes that ran twice, its engine closed
// When the engine is reopened at the same instant, then after a minute, then after five, with
//   its schedules woken each time
// Then the admitted occurrences are not replayed, and only the new one is admitted
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_does_not_replay_an_admitted_occurrence() {
    let (dir, clock, engine) = engine_at("2026-12-09T09:00:00Z");
    approved(
        &engine,
        &cron_workflow("cinq", "*/5 * * * *", "UTC", Some("all")),
    )
    .await;
    wake_every(&engine, &clock, Duration::from_secs(300), 2).await;
    assert_eq!(occurrences(&engine, "cinq").len(), 2);
    engine.close();

    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 0);
    clock.advance(Duration::from_secs(60));
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 0);
    assert_eq!(
        occurrences(&engine, "cinq"),
        ["2026-12-09T09:05:00Z", "2026-12-09T09:10:00Z"]
    );
    clock.advance(Duration::from_secs(240));
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 1);
    assert_eq!(
        occurrences(&engine, "cinq"),
        [
            "2026-12-09T09:05:00Z",
            "2026-12-09T09:10:00Z",
            "2026-12-09T09:15:00Z"
        ]
    );
    assert_eq!(runs_of(&engine, "cinq").len(), 3);
}

// Given three workflows every five minutes, with the policies once, all and skip, approved at
//   09:00 and left while their engine is closed until 09:18
// When the engine is reopened and woken, then again at 09:20
// Then once runs the latest of the three missed, all runs the three, skip none, and each runs
//   the 09:20 occurrence
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missed_occurrence_follows_the_chosen_policy() {
    let (dir, clock, engine) = engine_at("2026-12-09T09:00:00Z");
    for policy in ["once", "all", "skip"] {
        approved(
            &engine,
            &cron_workflow(policy, "*/5 * * * *", "UTC", Some(policy)),
        )
        .await;
    }
    engine.close();
    clock.advance(Duration::from_secs(18 * 60));
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    engine.wake_due_clocks().await.unwrap();
    assert_eq!(occurrences(&engine, "once"), ["2026-12-09T09:15:00Z"]);
    assert_eq!(
        occurrences(&engine, "all"),
        [
            "2026-12-09T09:05:00Z",
            "2026-12-09T09:10:00Z",
            "2026-12-09T09:15:00Z"
        ]
    );
    assert!(occurrences(&engine, "skip").is_empty());
    assert_eq!(runs_of(&engine, "once").len(), 1);
    assert_eq!(runs_of(&engine, "all").len(), 3);
    assert!(runs_of(&engine, "skip").is_empty());
    engine.close();

    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 0);
    clock.advance(Duration::from_secs(3 * 60));
    engine.wake_due_clocks().await.unwrap();
    assert_eq!(
        occurrences(&engine, "once"),
        ["2026-12-09T09:15:00Z", "2026-12-09T09:20:00Z"]
    );
    assert_eq!(occurrences(&engine, "all").len(), 4);
    assert_eq!(occurrences(&engine, "skip"), ["2026-12-09T09:20:00Z"]);
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM run WHERE state='succeeded'"
        ),
        "7"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_durable_skip_is_not_an_event_or_run_even_if_the_clock_moves_back() {
    let (dir, clock, engine) = engine_at("2026-12-09T09:00:00Z");
    approved(
        &engine,
        &cron_workflow("skip", "*/5 * * * *", "UTC", Some("skip")),
    )
    .await;
    engine.close();
    clock.advance(Duration::from_secs(18 * 60));
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 0);
    engine.close();

    // At 09:16 the old 09:15 occurrence looks on time unless the skipped window survived.
    let clock = ControlledClock::new(at("2026-12-09T09:16:00Z"));
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 0);
    assert!(occurrences(&engine, "skip").is_empty());
    assert!(runs_of(&engine, "skip").is_empty());
    let view = cron_of(&engine, "skip");
    assert_eq!(
        (view.last, view.last_run_id, view.last_run_state),
        (None, None, None)
    );
    engine
        .store
        .execute_batch_for_test("UPDATE persona SET state='paused' WHERE id='budget'".into())
        .await;
    assert_eq!(cron_of(&engine, "skip").waiting, 0);
    clock.advance(Duration::from_secs(4 * 60));
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 0);
    assert_eq!(cron_of(&engine, "skip").waiting, 1);
}

// Given a workflow every five minutes that takes every missed occurrence, its engine closed
//   for three hours
// When the engine is reopened
// Then the bound of 24 holds: one run carries the latest occurrence rather than the 36 missed
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_longer_absence_than_the_bound_runs_once() {
    let (dir, clock, engine) = engine_at("2026-12-09T09:00:00Z");
    approved(
        &engine,
        &cron_workflow("cinq", "*/5 * * * *", "UTC", Some("all")),
    )
    .await;
    engine.close();
    clock.advance(Duration::from_secs(3 * 3600));
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    engine.wake_due_clocks().await.unwrap();
    assert_eq!(occurrences(&engine, "cinq"), ["2026-12-09T12:00:00Z"]);
    clock.advance(Duration::from_secs(25 * 5 * 60));
    engine.close();
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    engine.wake_due_clocks().await.unwrap();
    assert_eq!(
        occurrences(&engine, "cinq").len(),
        2,
        "25 missed: the latest only"
    );
    clock.advance(Duration::from_secs(24 * 5 * 60));
    engine.close();
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    engine.wake_due_clocks().await.unwrap();
    assert_eq!(
        occurrences(&engine, "cinq").len(),
        26,
        "24 missed: every one"
    );
}

// Given a recurring workflow while its persona is paused, then while it is disabled
// When the clock passes two occurrences and is woken, then the hold is released
// Then nothing is admitted meanwhile and the view says the two wait; once released, the
//   workflow's policy admits what waited
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_or_invalid_workflow_keeps_its_occurrences_until_it_takes_them() {
    for (hold, release) in [
        (
            "UPDATE persona SET state='paused' WHERE id='budget';",
            "UPDATE persona SET state='enabled' WHERE id='budget';",
        ),
        (
            "UPDATE workflow SET state='invalid' WHERE id='cinq';",
            "UPDATE workflow SET state='enabled' WHERE id='cinq';",
        ),
    ] {
        let (_dir, clock, engine) = engine_at("2026-12-09T09:00:00Z");
        approved(
            &engine,
            &cron_workflow("cinq", "*/5 * * * *", "UTC", Some("all")),
        )
        .await;
        engine.store.execute_batch_for_test(hold.into()).await;
        clock.advance(Duration::from_secs(11 * 60));
        assert_eq!(engine.wake_due_clocks().await.unwrap(), 0, "{hold}");
        assert!(occurrences(&engine, "cinq").is_empty(), "{hold}");
        let view = cron_of(&engine, "cinq");
        assert_eq!((view.state.as_str(), view.waiting), ("due", 2), "{hold}");
        engine.store.execute_batch_for_test(release.into()).await;
        assert_eq!(engine.wake_due_clocks().await.unwrap(), 2, "{release}");
        assert_eq!(
            occurrences(&engine, "cinq"),
            ["2026-12-09T09:05:00Z", "2026-12-09T09:10:00Z"]
        );
        let view = cron_of(&engine, "cinq");
        assert_eq!((view.state.as_str(), view.waiting), ("scheduled", 0));
    }
}

// Given a home
// When workflows name an invalid expression, a step faster than a minute, a field out of range,
//   an unknown zone or policy, a schedule beside another subscription or on another kind, or no
//   expression at all
// Then each is refused with a diagnostic naming what is wrong, before any question
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invalid_schedule_is_refused_with_a_diagnostic() {
    let (_dir, _clock, engine) = fresh();
    let mut beside = cron_workflow("e", "*/5 * * * *", "UTC", None);
    beside["subscribe"] = json!([
        {"event": "clock.cron@1", "expression": "*/5 * * * *", "timezone": "UTC"},
        {"event": "owner.note@1"}
    ]);
    let mut on_note = cron_workflow("f", "*/5 * * * *", "UTC", None);
    on_note["subscribe"] = json!([{"event": "owner.note@1", "expression": "*/5 * * * *"}]);
    let mut bare = cron_workflow("g", "*/5 * * * *", "UTC", None);
    bare["subscribe"] = json!([{"event": "clock.cron@1"}]);
    for (workflow, code, path) in [
        (
            cron_workflow("a", "61 * * * *", "UTC", None),
            "invalid_schedule",
            "/subscribe/0/expression",
        ),
        (
            cron_workflow("b", "*/30 * * * * *", "UTC", None),
            "invalid_schedule",
            "/subscribe/0/expression",
        ),
        (
            cron_workflow("c", "* * *", "UTC", None),
            "invalid_schedule",
            "/subscribe/0/expression",
        ),
        (
            cron_workflow("d", "0 14 * * *", "Mars/Olympus", None),
            "invalid_schedule",
            "/subscribe/0/timezone",
        ),
        (
            cron_workflow("h", "0 14 * * *", "UTC", Some("forever")),
            "invalid_schedule",
            "/subscribe/0/catch_up",
        ),
        (beside, "clock_not_alone", ""),
        (on_note, "unexpected_schedule", ""),
        (bare, "missing_schedule", ""),
    ] {
        let found = refused(&engine, &workflow).await;
        let hit = found
            .iter()
            .find(|d| d.code == code && d.path.starts_with(path))
            .unwrap_or_else(|| panic!("{code} {path}: {found:?}"));
        assert!(!hit.message.is_empty());
    }
    let found = refused(&engine, &cron_workflow("a", "*/30 * * * * *", "UTC", None)).await;
    assert!(
        found.iter().any(|d| d.message.contains("second")),
        "names the step: {found:?}"
    );
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM run_question"),
        "0"
    );
}

// Given the recurring worker running with a workflow every minute, approved while it sleeps
// When the clock moves 59 seconds, then one more, then thirty more, then a minute
// Then the first run comes at the minute and not before, the next only at the following minute,
//   and the worker holds no more than its two waits meanwhile
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_worker_wakes_once_a_minute_and_runs_through_the_loop() {
    let (_dir, clock, engine) = engine_at("2026-12-09T09:00:00Z");
    let worker = serving(&engine);
    approved(&engine, &cron_workflow("minute", "* * * * *", "UTC", None)).await;
    let settle = |expected: usize| {
        let engine = engine.clone();
        async move {
            for _ in 0..100 {
                let runs = runs_of(&engine, "minute");
                if runs.len() == expected && runs.iter().all(|(_, s)| s == "succeeded") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            runs_of(&engine, "minute")
        }
    };
    clock.advance(Duration::from_secs(59));
    assert!(settle(0).await.is_empty(), "nothing before the minute");
    clock.advance(Duration::from_secs(1));
    let runs = settle(1).await;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1, "succeeded");
    clock.advance(Duration::from_secs(30));
    assert_eq!(settle(1).await.len(), 1, "no second wake within the minute");
    assert!(clock.pending_waits() <= 2, "{}", clock.pending_waits());
    clock.advance(Duration::from_secs(30));
    let runs = settle(2).await;
    worker.abort();
    assert_eq!(runs.len(), 2);
    assert!(runs.iter().all(|(_, s)| s == "succeeded"));
    assert_eq!(
        occurrences(&engine, "minute"),
        ["2026-12-09T09:01:00Z", "2026-12-09T09:02:00Z"]
    );
}

// Given three recurring workflows every five minutes with policies once, all and skip, all paused
//   at 09:00 and the clock woken every five minutes for twenty minutes
// When each is resumed at 09:20 and the clock is woken
// Then nothing was admitted during the pause; once runs the latest occurrence once, all runs
//   every missed occurrence, skip runs only the on-time occurrence and none of the missed ones
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_recurring_workflow_waits_and_catches_up_per_policy() {
    let (_dir, clock, engine) = engine_at("2026-12-09T09:00:00Z");
    for policy in ["once", "all", "skip"] {
        approved(
            &engine,
            &cron_workflow(policy, "*/5 * * * *", "UTC", Some(policy)),
        )
        .await;
        engine.pause_workflow(policy).await.unwrap();
    }
    for _ in 0..4 {
        clock.advance(Duration::from_secs(300));
        assert_eq!(engine.wake_due_clocks().await.unwrap(), 0);
        for policy in ["once", "all", "skip"] {
            assert!(occurrences(&engine, policy).is_empty(), "{policy}");
            assert!(runs_of(&engine, policy).is_empty(), "{policy}");
        }
    }
    for policy in ["once", "all", "skip"] {
        engine.resume_workflow(policy).await.unwrap();
    }
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 6);
    assert_eq!(occurrences(&engine, "once"), ["2026-12-09T09:20:00Z"]);
    assert_eq!(
        occurrences(&engine, "all"),
        [
            "2026-12-09T09:05:00Z",
            "2026-12-09T09:10:00Z",
            "2026-12-09T09:15:00Z",
            "2026-12-09T09:20:00Z"
        ]
    );
    assert_eq!(occurrences(&engine, "skip"), ["2026-12-09T09:20:00Z"]);
    assert_eq!(runs_of(&engine, "once").len(), 1);
    assert_eq!(runs_of(&engine, "all").len(), 4);
    assert_eq!(runs_of(&engine, "skip").len(), 1);
    assert!(
        runs_of(&engine, "all")
            .iter()
            .all(|(_, state)| state == "succeeded")
    );
    let view = cron_of(&engine, "once");
    assert_eq!((view.state.as_str(), view.waiting), ("scheduled", 0));
}

// Given a skip-policy warning workflow every five minutes paused at 09:00
// When the clock reaches 09:18 while paused and is woken, then the workflow is resumed and woken
//   at 09:18, then at 09:20
// Then the paused scan advances no skipped cursor and admits nothing; once resumed the missed
//   window is skipped, and the next on-time occurrence runs
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_scan_never_advances_a_skipped_window() {
    let (_dir, clock, engine) = engine_at("2026-12-09T09:00:00Z");
    approved(
        &engine,
        &cron_workflow("skip", "*/5 * * * *", "UTC", Some("skip")),
    )
    .await;
    engine.pause_workflow("skip").await.unwrap();
    clock.advance(Duration::from_secs(18 * 60));
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 0);
    assert!(occurrences(&engine, "skip").is_empty());
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM kv_entry WHERE owner_kind='clock.skip'"
        ),
        "0"
    );
    engine.resume_workflow("skip").await.unwrap();
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 0);
    assert!(occurrences(&engine, "skip").is_empty());
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM kv_entry WHERE owner_kind='clock.skip'"
        ),
        "1"
    );
    clock.advance(Duration::from_secs(2 * 60));
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 1);
    assert_eq!(occurrences(&engine, "skip"), ["2026-12-09T09:20:00Z"]);
}

// Given three recurring workflows every five minutes with policies once, all and skip, all paused
//   at 09:00 for twenty minutes
// When each pause is read, each is resumed and the worker wakes
// Then once previews one occurrence and admits it, all previews four and admits them, skip
//   previews only the on-time occurrence and admits it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_workflow_names_the_cron_runs_and_the_worker_admits_them() {
    let (_dir, clock, engine) = engine_at("2026-12-09T09:00:00Z");
    for policy in ["once", "all", "skip"] {
        approved(
            &engine,
            &cron_workflow(policy, "*/5 * * * *", "UTC", Some(policy)),
        )
        .await;
        engine.pause_workflow(policy).await.unwrap();
    }
    clock.advance(Duration::from_secs(20 * 60));
    let catch_up = |policy: &str| engine.workflow_pause(policy).unwrap().unwrap().catch_up;
    assert_eq!(catch_up("once"), ["2026-12-09T09:20:00Z"]);
    assert_eq!(
        catch_up("all"),
        [
            "2026-12-09T09:05:00Z",
            "2026-12-09T09:10:00Z",
            "2026-12-09T09:15:00Z",
            "2026-12-09T09:20:00Z"
        ]
    );
    assert_eq!(catch_up("skip"), ["2026-12-09T09:20:00Z"]);
    for policy in ["once", "all", "skip"] {
        engine.resume_workflow(policy).await.unwrap();
    }
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 6);
    assert_eq!(occurrences(&engine, "once"), ["2026-12-09T09:20:00Z"]);
    assert_eq!(
        occurrences(&engine, "all"),
        [
            "2026-12-09T09:05:00Z",
            "2026-12-09T09:10:00Z",
            "2026-12-09T09:15:00Z",
            "2026-12-09T09:20:00Z"
        ]
    );
    assert_eq!(occurrences(&engine, "skip"), ["2026-12-09T09:20:00Z"]);
}

// Given a recurring workflow every five minutes with catch_up once and a cap of two runs per day
// When the clock passes four occurrences on the same day, then a later one that day, then one
//   after midnight in Paris
// Then only the first two occurrences are admitted and run; the rest are skipped and never
//   replayed; the next Paris day admits one new occurrence
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daily_cap_skips_cron_occurrences_and_keeps_them_unreplayed() {
    let (_dir, clock, engine) = engine_at("2026-12-09T09:00:00Z");
    let mut workflow = cron_workflow("cap", "*/5 * * * *", "UTC", Some("once"));
    workflow["limits"]["runs_per_day"] = json!(2);
    approved(&engine, &workflow).await;
    for _ in 0..4 {
        clock.advance(Duration::from_secs(5 * 60));
        engine.wake_due_clocks().await.unwrap();
    }
    assert_eq!(
        occurrences(&engine, "cap"),
        ["2026-12-09T09:05:00Z", "2026-12-09T09:10:00Z"]
    );
    assert_eq!(runs_of(&engine, "cap").len(), 2);
    clock.advance(Duration::from_secs(15 * 60));
    engine.wake_due_clocks().await.unwrap();
    assert_eq!(
        occurrences(&engine, "cap"),
        ["2026-12-09T09:05:00Z", "2026-12-09T09:10:00Z"]
    );
    clock.advance(Duration::from_secs(14 * 3600 + 30 * 60));
    engine.wake_due_clocks().await.unwrap();
    assert_eq!(
        occurrences(&engine, "cap"),
        [
            "2026-12-09T09:05:00Z",
            "2026-12-09T09:10:00Z",
            "2026-12-10T00:05:00Z"
        ]
    );
    assert_eq!(runs_of(&engine, "cap").len(), 3);
}

// Given a recurring workflow every five minutes paused before the engine closes
// When the engine is reopened twenty minutes later and woken while still paused, then resumed
// Then nothing is admitted during the pause after the restart, and one catch-up run follows
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_while_paused_admits_nothing_and_catches_up_after_resume() {
    let (dir, clock, engine) = engine_at("2026-12-09T09:00:00Z");
    approved(
        &engine,
        &cron_workflow("cinq", "*/5 * * * *", "UTC", Some("once")),
    )
    .await;
    engine.pause_workflow("cinq").await.unwrap();
    engine.close();
    clock.advance(Duration::from_secs(20 * 60));
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 0);
    assert!(occurrences(&engine, "cinq").is_empty());
    assert!(runs_of(&engine, "cinq").is_empty());
    engine.resume_workflow("cinq").await.unwrap();
    assert_eq!(engine.wake_due_clocks().await.unwrap(), 1);
    assert_eq!(occurrences(&engine, "cinq"), ["2026-12-09T09:20:00Z"]);
    let runs = runs_of(&engine, "cinq");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1, "succeeded");
}

// Given a cron workflow every five minutes taking every missed occurrence and capped at one run
//   per day, paused before three occurrences come due
// When the pause is read, then the workflow is resumed and the worker wakes
// Then the preview lists only the first occurrence the cap leaves room for, says two are skipped
//   by the cap, and the worker admits exactly what the preview listed
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_workflow_lists_only_the_cron_runs_the_daily_cap_allows() {
    let (_dir, clock, engine) = engine_at("2026-12-09T09:00:00Z");
    let mut workflow = cron_workflow("daily", "*/5 * * * *", "UTC", Some("all"));
    workflow["limits"]["runs_per_day"] = json!(1);
    approved(&engine, &workflow).await;
    engine.pause_workflow("daily").await.unwrap();
    clock.advance(Duration::from_secs(900));
    engine.wake_due_clocks().await.unwrap();
    assert!(occurrences(&engine, "daily").is_empty());
    let paused = engine.workflow_pause("daily").unwrap().unwrap();
    assert!(
        paused
            .sentences
            .contains(&"2 échéance(s) ignorée(s) : plafond quotidien atteint".to_owned()),
        "{paused:?}"
    );
    engine.resume_workflow("daily").await.unwrap();
    engine.wake_due_clocks().await.unwrap();
    assert_eq!(paused.catch_up, occurrences(&engine, "daily"));
}

// Given a cron run that asks the owner, then calls a workflow, the clock and the run worker
//   both asleep
// When the owner answers from Telegram and the clock does not move
// Then the run goes on at once, through the called workflow, to its end, without a new occurrence
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answered_cron_run_resumes_while_the_workers_sleep() {
    let (_dir, clock, engine) = engine_at("2026-12-09T09:01:00Z");
    let mut child = super::callable::callable_definition("child", &["budget"], &[]);
    child["steps"] = json!([{"id": "reply", "output": {"echo": "event.payload.reference"}}]);
    approved(&engine, &child).await;
    let mut asking = cron_workflow("choix", "*/5 * * * *", "UTC", None);
    let said = |id: &str| json!([{"id": id, "output": {"seen": "True"}}]);
    asking["steps"] = json!([
        {"id": "which", "ask": {"context": "'Garder ?'", "options": ["keep", "drop"],
            "on_answer": {"keep": said("kept"), "drop": said("dropped")},
            "on_refused": said("refused")}},
        {"id": "invoke", "call": {"workflow": "child", "arguments": {"reference": "'R'"}}}
    ]);
    approved(&engine, &asking).await;
    clock.set_wall(at("2026-12-09T09:05:00Z"));
    engine.wake_due_clocks().await.unwrap();
    let [(run, state)] = <[_; 1]>::try_from(runs_of(&engine, "choix")).unwrap();
    assert_eq!(state, "waiting");

    let worker = serving(&engine);
    // The clock's loop and the run worker.
    tokio::time::timeout(Duration::from_secs(5), async {
        while clock.pending_waits() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    })
    .await
    .unwrap();
    let question = super::ask::pending_question(&engine, &run).await;
    engine
        .answer_run_question(&question.id, &question.binding, "keep", Client::Telegram)
        .await
        .unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        while runs_of(&engine, "choix")[0].1 != "succeeded" {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    worker.abort();
    assert!(ended.is_ok(), "{:?}", runs_of(&engine, "choix"));
    assert_eq!(runs_of(&engine, "choix").len(), 1);
    assert_eq!(runs_of(&engine, "child")[0].1, "succeeded");
    let path: Vec<_> = engine.run(&run).unwrap().unwrap().path;
    let nodes: Vec<_> = path.iter().map(|step| step.node_id.as_str()).collect();
    assert_eq!(nodes, ["which", "kept", "invoke"]);
}

/// Budget, whose turn never ends.
struct Hung(std::sync::atomic::AtomicUsize);

impl crate::ports::agents::PersonaAgents for Hung {
    fn serves(&self, persona: &str) -> bool {
        persona == "budget"
    }

    fn run(&self, _: crate::ports::agents::AgentRequest) -> crate::ports::agents::AgentFuture<'_> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::pin(std::future::pending())
    }
}

async fn until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{what}");
}

// Given a recurring workflow whose step hangs
// When another one comes due meanwhile, then the first again, and the owner finishes a task a third
//   one waits for
// Then the two others finish, and the first one's next run waits for the one going on
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hung_step_does_not_delay_another_workflow() {
    let (_dir, clock, engine) = engine_at("2026-12-09T09:00:00Z");
    let agents = std::sync::Arc::new(Hung(Default::default()));
    engine.set_agents(agents.clone());
    let mut hung = cron_workflow("hung", "*/5 * * * *", "UTC", None);
    hung["steps"] = json!([{"id": "think", "agent": {
        "goal": "Think.", "arguments": {}, "tools": [], "max_turns": 1,
        "max_output_tokens": 64, "timeout_s": 60}}, {"id": "seen", "output": {"seen": "True"}}]);
    approved(&engine, &hung).await;
    approved(&engine, &cron_workflow("quick", "7 * * * *", "UTC", None)).await;
    let worker = serving(&engine);
    clock.advance(Duration::from_secs(5 * 60));
    until("the hung step is asked", || {
        agents.0.load(std::sync::atomic::Ordering::SeqCst) == 1
    })
    .await;
    clock.advance(Duration::from_secs(5 * 60));
    until("the other workflow finishes meanwhile", || {
        runs_of(&engine, "quick")
            .iter()
            .any(|(_, state)| state == "succeeded")
    })
    .await;
    let task = super::owner_done::owner_task(&engine, &clock).await;
    let mut after = cron_workflow("after", "0 0 1 1 *", "UTC", None);
    after["subscribe"] = json!([{"event": "kanban.owner_done@1", "task_id": task, "revision": 0}]);
    approved(&engine, &after).await;
    engine.finish_task_as_owner(&task, 0).await.unwrap();
    until("another source's run finishes meanwhile", || {
        runs_of(&engine, "after")
            .iter()
            .any(|(_, state)| state == "succeeded")
    })
    .await;
    let states: Vec<String> = runs_of(&engine, "hung").into_iter().map(|r| r.1).collect();
    assert_eq!(
        states.iter().filter(|s| *s == "running").count(),
        1,
        "{states:?}"
    );
    assert_eq!(
        states.iter().filter(|s| *s == "queued").count(),
        1,
        "{states:?}"
    );
    worker.abort();
}

// Given a recurring workflow capped at two runs a day, paused at times
// When the owner starts it by hand, presses twice, and its hour comes
// Then each press gives one run marked by hand, the limits hold, and the schedule is unchanged
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_by_hand_is_one_run_under_the_same_limits() {
    use crate::engine::HandStart;
    let (_dir, clock, engine) = engine_at("2026-12-09T09:00:00Z");
    let mut daily = cron_workflow("veille", "0 12 * * *", "UTC", None);
    daily["limits"]["runs_per_day"] = json!(2);
    approved(&engine, &daily).await;
    let next = cron_of(&engine, "veille").next;

    let HandStart::Started(run) = engine.start_by_hand("veille").await.unwrap() else {
        panic!("not started");
    };
    assert_eq!(
        engine.start_by_hand("veille").await.unwrap(),
        HandStart::Already(run.clone())
    );
    engine.wake_due_clocks().await.unwrap();
    let detail = engine.run(&run).unwrap().unwrap();
    assert_eq!(detail.item.state, "succeeded");
    assert!(detail.item.by_hand);
    assert_eq!(cron_of(&engine, "veille").next, next);

    clock.advance(Duration::from_secs(3 * 3600));
    engine.wake_due_clocks().await.unwrap();
    assert_eq!(
        occurrences(&engine, "veille").len(),
        2,
        "{:?}",
        occurrences(&engine, "veille")
    );
    let runs = runs_of(&engine, "veille");
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert_eq!(
        engine.start_by_hand("veille").await.unwrap(),
        HandStart::Refused("runs_per_day_reached")
    );
    assert_eq!(
        engine.start_by_hand("absent").await.unwrap(),
        HandStart::Missing
    );

    clock.advance(Duration::from_secs(24 * 3600));
    engine.pause_persona("budget").await.unwrap();
    assert_eq!(
        engine.start_by_hand("veille").await.unwrap(),
        HandStart::Refused("persona_paused")
    );
}

// Given approved workflows for the owner note, the one-shot clock and cron with policies once,
//   all and skip
// When each is paused
// Then each says what becomes of its trigger's events, a paused persona is said to hold them, and
//   an unknown workflow says nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pause_says_what_becomes_of_each_triggers_events() {
    let (_dir, _clock, engine) = engine_at("2026-12-09T09:00:00Z");
    let woken_by = |id: &str, subscription: Value| {
        let mut definition = cron_workflow(id, "*/5 * * * *", "UTC", None);
        definition["subscribe"] = json!([subscription]);
        definition
    };
    for definition in [
        woken_by("notes", json!({"event": "owner.note@1"})),
        woken_by(
            "ponctuel",
            json!({"event": "clock.once@1", "at": "2026-12-09T11:00:00+01:00"}),
        ),
        cron_workflow("once", "*/5 * * * *", "UTC", Some("once")),
        cron_workflow("all", "*/5 * * * *", "UTC", Some("all")),
        cron_workflow("skip", "*/5 * * * *", "UTC", Some("skip")),
    ] {
        approved(&engine, &definition).await;
    }
    for (id, sentence) in [
        ("notes", "Une note envoyée pendant la pause sera refusée."),
        (
            "ponctuel",
            "L'échéance ponctuelle passée pendant la pause s'exécutera une fois à la reprise.",
        ),
        (
            "once",
            "À la reprise, rattrapage des échéances manquées : une seule exécution.",
        ),
        (
            "all",
            "À la reprise, rattrapage des échéances manquées : chaque échéance manquée, dans la limite habituelle.",
        ),
        (
            "skip",
            "À la reprise, rattrapage des échéances manquées : aucune.",
        ),
    ] {
        let running = engine.workflow_pause(id).unwrap().unwrap();
        assert_eq!(
            running.sentences,
            ["Aucune exécution n’est en cours.", sentence],
            "{id}"
        );
    }
    engine.pause_workflow("once").await.unwrap();
    engine
        .store
        .execute_batch_for_test("UPDATE persona SET state='paused' WHERE id='budget';".into())
        .await;
    let held = engine.workflow_pause("once").unwrap().unwrap();
    assert!(
        held.sentences
            .iter()
            .any(|s| s == "Son persona est en pause : rien ne partira avant qu’il reprenne."),
        "{held:?}"
    );
    assert_eq!(engine.workflow_pause("absent").unwrap(), None);
    assert_eq!(engine.pause_workflow("absent").await.unwrap(), None);
}
