//! An approval that a stop, a full disk or a request gone away leaves half done on the files.

use super::*;

/// The real host, killed at the moment the engine has recorded an answer.
struct Killed(Port);

struct Never(Option<Box<dyn Prepared>>);

impl Prepared for Never {
    fn commit(mut self: Box<Self>) {
        // What a killed process does: nothing, not even its destructors.
        std::mem::forget(self.0.take());
    }
}

impl ExtensionHost for Killed {
    fn prepare(&self, approval: Approval) -> PreparedFuture<'_> {
        Box::pin(async move {
            let ready = self.0.prepare(approval).await?;
            Ok(Box::new(Never(Some(ready))) as Box<dyn Prepared>)
        })
    }
}

impl Home {
    /// Bosco is killed at the next answer; what starts again after it.
    pub(super) fn killed(&self) -> Arc<Extensions> {
        let port = Port(Arc::downgrade(&self.extensions));
        self.engine.set_extensions(Arc::new(Killed(port)));
        let worker = crate::n1::test_worker().worker();
        let again = Extensions::new(&self.dirs, self.engine.clone(), worker);
        Arc::new(again)
    }
}

fn applied(home: &Home) -> usize {
    let data = Data::existing(&home.extensions.data("garden"));
    data.unwrap().applied().unwrap().len()
}

// Given a change of schema approved, and Bosco killed before the data took its place
// When Bosco starts again
// Then the change is finished from the file made ready, and nothing of the owner's is lost
#[tokio::test]
async fn a_stop_after_the_answer_is_finished_at_the_next_start() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    let again = home.killed();
    home.approve(second()).await;
    assert_eq!(applied(&home), 1);
    Arc::clone(&again).start().await;
    let detail = again.detail("garden").unwrap().unwrap();
    assert_eq!(detail.item.state, "active", "{:?}", detail.item.reason);
    assert_eq!(detail.copies.len(), 1);
    assert_eq!((home.rows(), applied(&home)), (1, 2));
    assert!(again.unfinished_ids().is_empty());
}

// Given the same stop, and a disk that refuses the change of files
// When the page is opened, a button pressed, the data exported and the start tried
// Then each is refused saying that Bosco has not finished, and nothing runs on the old data as if
//   it were the new; once the disk accepts, the next opening finishes and answers
#[tokio::test]
async fn nothing_runs_on_an_extension_whose_change_is_not_finished() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    let again = home.killed();
    home.approve(second()).await;
    let copies = again.copies("garden");
    let _ = fs::remove_dir_all(&copies);
    fs::write(&copies, "a file where the folder should be").unwrap();
    let with = json!({"name": "Thym", "every": 3, "place": "salon"});
    let with = with.as_object().unwrap();
    let view = again.view("garden", "page", &Map::new(), false).await;
    let press = again.press("garden", "add", with, "press-1", 2).await;
    let export = again.export("garden").await;
    for why in [
        view.unwrap_err(),
        press.unwrap_err(),
        export.unwrap_err(),
        again.propose_back("garden", 1).await.unwrap_err(),
    ] {
        assert!(why.contains("n’a pas fini"), "{why}");
    }
    assert_eq!(applied(&home), 1);
    fs::remove_file(&copies).unwrap();
    let shown = again.view("garden", "page", &Map::new(), false).await;
    assert_eq!(shown.unwrap().version, 2);
    assert_eq!((home.rows(), applied(&home)), (1, 2));
}

// Given removals approved, the data kept once and erased once, and Bosco killed at the answer
// When Bosco starts again
// Then the folder is where he asked, and an extension of the same name starts from nothing
#[tokio::test]
async fn a_removal_cut_short_is_finished_too() {
    for (option, left) in [(APPROVE, 1), (APPROVE_ERASE, 0)] {
        let home = Home::new();
        home.approve(garden()).await;
        home.add("Basilic").await;
        let id = home.extensions.propose_removal("garden").await.unwrap();
        let again = home.killed();
        let card = home.engine.card(&id).unwrap().unwrap();
        home.answer(&card, option).await;
        let dir = again.dir("garden");
        assert!(dir.exists());
        Arc::clone(&again).start().await;
        assert!(!dir.exists());
        let aside = home.dirs.data_dir.join("extensions-removed");
        let kept: Vec<_> = fs::read_dir(aside)
            .into_iter()
            .flatten()
            .flatten()
            .collect();
        assert_eq!(kept.len(), left);
        if let Some(kept) = kept.first() {
            let mut data = Data::existing(&kept.path().join("data.sqlite")).unwrap();
            assert!(data.tables().contains(&("plant".to_owned(), 1)));
        }
        home.engine
            .set_extensions(Arc::new(Port(Arc::downgrade(&again))));
        home.approve(garden()).await;
        assert_eq!(home.rows(), 0);
    }
}

// Given data made ready for an approval that never came: the card was refused in the meantime
// When the extension is used
// Then what was made ready is dropped and the data is as it was
#[tokio::test]
async fn what_was_made_ready_for_nothing_is_dropped() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    let files = Some(second());
    let approval = Approval {
        id: "garden".into(),
        version: 2,
        base: Some(1),
        files,
        option: APPROVE.into(),
        trial: None,
        compared: None,
        aside: None,
    };
    let port = Port(Arc::downgrade(&home.extensions));
    drop(
        port.prepare(approval)
            .await
            .unwrap_or_else(|why| panic!("{why}")),
    );
    assert!(home.extensions.next("garden", 2).exists());
    assert!(home.page().await.error.is_none());
    assert_eq!(applied(&home), 1);
    assert!(!home.extensions.next("garden", 2).exists());
    assert!(home.extensions.unfinished_ids().is_empty());
}

// Given an extension whose data file is gone
// When its page is opened and Bosco starts
// Then neither makes an empty file in its place: he reads that it is missing, not zeros
#[tokio::test]
async fn missing_data_is_never_an_empty_page() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    erase(&home.extensions.data("garden"));
    let opened = home
        .extensions
        .view("garden", "page", &Map::new(), false)
        .await;
    assert!(opened.unwrap_err().contains("n’est pas là"));
    Arc::clone(&home.extensions).start().await;
    assert_eq!(home.extensions.list().unwrap()[0].state, "suspended");
    assert!(!home.extensions.data("garden").exists());
}
