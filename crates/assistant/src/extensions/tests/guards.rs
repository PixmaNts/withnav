//! A call whose caller went away goes on in its blocking work: what it held stays held until that
//! work ends.

use std::time::Duration;

use super::super::files::Moment;
use super::*;

/// Whether someone is writing the data at `path`.
fn writing(path: &std::path::Path) -> bool {
    let Ok(db) = rusqlite::Connection::open(path) else {
        return false;
    };
    db.busy_timeout(Duration::ZERO).unwrap();
    path.exists() && db.execute_batch("BEGIN IMMEDIATE; ROLLBACK").is_err()
}

async fn until(what: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while !what() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

/// A backup under way: a call that writes stops at its commit until it is dropped.
fn backup(home: &Home) -> Moment {
    Moment::alone(&home.extensions.root(), Duration::ZERO)
        .unwrap()
        .unwrap()
}

// Given a button whose write waits for a backup
// When whoever pressed it goes away, and someone presses again
// Then the next write and an approval wait until the first write ended, and both rows are there
#[tokio::test]
async fn a_cancelled_press_holds_its_data_until_its_write_ends() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    let held = backup(&home);
    let extensions = Arc::clone(&home.extensions);
    let press = tokio::spawn(async move {
        let with = json!({"name": "Thym", "every": 3, "place": "salon"});
        let with = with.as_object().unwrap();
        extensions.press("garden", "add", with, "cut", 1).await
    });
    let data = home.extensions.data("garden");
    until(|| writing(&data)).await;
    press.abort();
    assert!(press.await.unwrap_err().is_cancelled());

    let locks = home.extensions.locks("garden");
    assert!(locks.write.try_lock().is_err(), "another write may start");
    assert!(
        locks.file.try_write().is_err(),
        "an approval may replace it"
    );
    drop(held);
    home.add("Menthe").await;
    assert_eq!(home.rows(), 3);
}

// Given a trial whose write waits for a backup
// When the Coordinator's turn is cancelled
// Then the draft stays held until the trial's write ended: no card is made of half a trial
#[tokio::test]
async fn a_cancelled_trial_holds_its_draft_until_it_ends() {
    let home = Home::new();
    home.draft(&garden());
    // The extension's root, which the backup holds, is there before the trial.
    let held = backup(&home);
    let extensions = Arc::clone(&home.extensions);
    let attempt = tokio::spawn(async move {
        let args = json!({"id": "garden", "call": "add",
            "args": {"name": "Thym", "every": 3, "place": "salon"}});
        super::super::tools::attempted(&extensions, args).await
    });
    let data = drafts::dir(&home.dirs, "garden").join("trial.sqlite");
    until(|| writing(&data)).await;
    attempt.abort();
    assert!(attempt.await.unwrap_err().is_cancelled());

    let locks = home.extensions.locks("garden");
    assert!(locks.draft.try_lock().is_err(), "the draft may be proposed");
    drop(held);
    let draft = tokio::time::timeout(Duration::from_secs(20), locks.draft.lock());
    drop(draft.await.unwrap());
}

// Given an approval whose files are being made while a backup copies
// When the request that carried it is gone
// Then nothing else starts on the extension until that work ended
#[tokio::test]
async fn a_cancelled_approval_holds_the_extension_until_its_work_ends() {
    let home = Home::new();
    home.approve(garden()).await;
    let held = backup(&home);
    let port = Port(Arc::downgrade(&home.extensions));
    let approval = Approval {
        id: "garden".into(),
        version: 2,
        files: Some(second()),
        base: Some(1),
        option: APPROVE.into(),
        trial: None,
        compared: None,
        aside: None,
    };
    let mut prepare = port.prepare(approval);
    let cut = tokio::time::timeout(Duration::from_millis(200), &mut prepare).await;
    assert!(cut.is_err());
    drop(prepare);

    let locks = home.extensions.locks("garden");
    assert!(locks.draft.try_lock().is_err());
    assert!(locks.write.try_lock().is_err());
    assert!(locks.file.try_read().is_err());
    drop(held);
    let file = tokio::time::timeout(Duration::from_secs(20), locks.file.write());
    drop(file.await.unwrap());
}
