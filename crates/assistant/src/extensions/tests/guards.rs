//! A call whose caller went away goes on in its blocking work: what it held stays held until that
//! work ends.

use std::path::Path;
use std::time::Duration;

use super::*;

/// Keeps every other writer out of the data at `path`.
fn stall(path: &Path) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    db
}

/// The task is by then in its blocking work, waiting on the data: it is cut there.
async fn cut<T: std::fmt::Debug>(task: tokio::task::JoinHandle<T>) {
    tokio::time::sleep(Duration::from_millis(500)).await;
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
}

// Given a button whose write waits for the data
// When whoever pressed it goes away, and someone presses again
// Then the next write and an approval wait until the first write ended, and both rows are there
#[tokio::test]
async fn a_cancelled_press_holds_its_data_until_its_write_ends() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    let held = stall(&home.extensions.data("garden"));
    let extensions = Arc::clone(&home.extensions);
    cut(tokio::spawn(async move {
        let with = json!({"name": "Thym", "every": 3, "place": "salon"});
        let with = with.as_object().unwrap();
        extensions
            .press("garden", "add", with, "cut", 1, Giver::Page)
            .await
    }))
    .await;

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

// Given a trial whose write waits for its data
// When the Coordinator's turn is cancelled
// Then the draft stays held until the trial's write ended: no card is made of half a trial
#[tokio::test]
async fn a_cancelled_trial_holds_its_draft_until_it_ends() {
    let home = Home::new();
    home.draft(&garden());
    let draft = home.extensions.draft("garden").unwrap();
    let data = home
        .extensions
        .tables(&draft, Tables::Copy, false)
        .await
        .unwrap();
    let held = stall(&data);
    let extensions = Arc::clone(&home.extensions);
    cut(tokio::spawn(async move {
        let args = json!({"id": "garden", "call": "add",
            "args": {"name": "Thym", "every": 3, "place": "salon"}});
        super::super::tools::attempted(&extensions, args).await
    }))
    .await;

    let locks = home.extensions.locks("garden");
    assert!(locks.draft.try_lock().is_err(), "the draft may be proposed");
    drop(held);
    let draft = tokio::time::timeout(Duration::from_secs(20), locks.draft.lock());
    drop(draft.await.unwrap());
}

// Given an approval whose files take a while to be made
// When the request that carried it is gone
// Then nothing else starts on the extension until that work ended
#[tokio::test]
async fn a_cancelled_approval_holds_the_extension_until_its_work_ends() {
    let home = Home::new();
    home.approve(garden()).await;
    let mut slow = second();
    let steps = format!(
        "{}-- step 3\nCREATE TABLE total AS WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 5000000) SELECT count(*) AS n FROM n;\n",
        slow[SCHEMA]
    );
    slow.insert(SCHEMA.into(), steps);
    let extensions = Arc::clone(&home.extensions);
    let approval = Approval {
        id: "garden".into(),
        version: 2,
        files: Some(slow),
        base: Some(1),
        option: APPROVE.into(),
        trial: None,
        compared: None,
        aside: None,
    };
    cut(tokio::spawn(async move {
        let port = Port(Arc::downgrade(&extensions));
        port.prepare(approval).await.map(|_| ())
    }))
    .await;

    let locks = home.extensions.locks("garden");
    assert!(locks.draft.try_lock().is_err());
    assert!(locks.write.try_lock().is_err());
    assert!(locks.file.try_read().is_err());
    let file = tokio::time::timeout(Duration::from_secs(20), locks.file.write());
    drop(file.await.unwrap());
}
