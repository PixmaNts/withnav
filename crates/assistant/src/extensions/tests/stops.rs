//! An approval that a stop leaves half done on the files.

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
}

// Given a page reading the data at the instant an approval is recorded
// When the data made ready takes its place
// Then it waits for the reading to end, and the version is in service on its own shape
#[tokio::test]
async fn an_approval_waits_out_a_reading_of_the_data() {
    let home = Home::new();
    home.approve(garden()).await;
    let path = home.extensions.data("garden");
    let (reading, started) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut data = Data::existing(&path).unwrap();
        data.tables();
        reading.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(1));
    });
    started.recv().unwrap();
    home.approve(second()).await;
    assert_eq!(applied(&home), 2);
    reader.join().unwrap();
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

// Given a removal that erases the data, recorded, and Bosco killed before the files followed
// When Bosco starts again
// Then the data is erased, not set aside, and the app installed again starts from nothing
#[tokio::test]
async fn a_stop_right_after_a_removal_is_finished_at_the_next_start() {
    let home = Home::new();
    home.approve(garden()).await;
    home.add("Basilic").await;
    let id = home.extensions.propose_removal("garden").await.unwrap();
    let proposal = home.proposal(&id).await;
    let again = home.killed();
    home.answer(&proposal, APPROVE_ERASE).await.unwrap();
    assert!(again.data("garden").exists());
    Arc::clone(&again).start().await;
    assert!(!again.dir("garden").exists());
    assert!(again.aside_list().unwrap().is_empty());
}
