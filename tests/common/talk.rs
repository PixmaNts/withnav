//! What a test does with a conversation, each step bounded by [`WAIT`](super::deadline::WAIT): one
//! that fails or never ends names the line of the test.

use std::future::Future;
use std::path::Path;

use ulid::Ulid;
use withnav::session::store::ChildLink;
use withnav::session::{MessageAccepted, Service, SessionMetadata, Subscription};

use super::deadline::soon;
use super::server::{captain_command, collect_until_live};

pub trait Talk {
    /// A new conversation in `workspace`, on the agent's own model.
    #[track_caller]
    fn open(&self, workspace: &Path) -> impl Future<Output = Ulid>;
    /// The same on `model`.
    #[track_caller]
    fn open_on(&self, workspace: &Path, model: &str) -> impl Future<Output = Ulid>;
    /// A sub-agent of `parent`.
    #[track_caller]
    fn child(&self, parent: Ulid, agent: &str, goal: &str) -> impl Future<Output = Ulid>;
    #[track_caller]
    fn close(&self, id: Ulid) -> impl Future<Output = ()>;
    /// What the history keeps of the sub-agent `child`.
    #[track_caller]
    fn link(&self, child: Ulid) -> impl Future<Output = ChildLink>;
    #[track_caller]
    fn summary(&self, id: Ulid) -> impl Future<Output = SessionMetadata>;
    /// Its events, from the first one.
    #[track_caller]
    fn follow(&self, id: Ulid) -> impl Future<Output = Subscription>;
    /// Sends `text` as the Captain.
    #[track_caller]
    fn say(&self, id: Ulid, text: &str) -> impl Future<Output = MessageAccepted>;
    /// Sends `text` and waits for the turn to end.
    fn converse(&self, id: Ulid, text: &str) -> impl Future<Output = ()>;
}

impl Talk for Service {
    #[track_caller]
    fn open(&self, workspace: &Path) -> impl Future<Output = Ulid> {
        soon(self.create_session(workspace, None, false))
    }

    #[track_caller]
    fn open_on(&self, workspace: &Path, model: &str) -> impl Future<Output = Ulid> {
        soon(self.create_session(workspace, Some(model), false))
    }

    #[track_caller]
    fn child(&self, parent: Ulid, agent: &str, goal: &str) -> impl Future<Output = Ulid> {
        soon(self.create_child_session(parent, agent, goal))
    }

    #[track_caller]
    fn close(&self, id: Ulid) -> impl Future<Output = ()> {
        soon(self.close_session(id))
    }

    #[track_caller]
    fn link(&self, child: Ulid) -> impl Future<Output = ChildLink> {
        let link = soon(self.child_metadata(child));
        async move { link.await.expect("a sub-agent") }
    }

    #[track_caller]
    fn summary(&self, id: Ulid) -> impl Future<Output = SessionMetadata> {
        soon(self.session_summary(id))
    }

    #[track_caller]
    fn follow(&self, id: Ulid) -> impl Future<Output = Subscription> {
        soon(self.subscribe(id, None))
    }

    #[track_caller]
    fn say(&self, id: Ulid, text: &str) -> impl Future<Output = MessageAccepted> {
        soon(self.send(captain_command(id, text.into())))
    }

    async fn converse(&self, id: Ulid, text: &str) {
        let sub = self.follow(id).await;
        self.send(captain_command(id, text.to_string()))
            .await
            .expect("send");
        collect_until_live(sub, |e| {
            e.kind == "turn.end" && e.payload["outcome"] == "done"
        })
        .await;
    }
}
