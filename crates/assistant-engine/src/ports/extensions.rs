//! The host's side of an extension's life. The engine keeps the versions, the proposals and the
//! owner's answers; the host keeps each extension's data, which an approval may change.

use std::future::Future;
use std::pin::Pin;

use assistant_core::extension::Files;

/// What the owner's approval is about to activate.
#[derive(Clone, Debug, PartialEq)]
pub struct Approval {
    pub id: String,
    pub version: i64,
    /// The version in service, if there is one.
    pub base: Option<i64>,
    /// The files of the new version; `None` when the extension is removed.
    pub files: Option<Files>,
    /// The option he chose, one of the card's.
    pub option: String,
    /// The digest of the trials' data the card was made of; other data is not what he approves.
    pub trial: Option<String>,
    /// What the card said of the data kept, by its digest; it must still be so.
    pub compared: Option<String>,
    /// The data set aside that takes the place of the present one.
    pub aside: Option<String>,
}

/// The data made ready for one approval. Dropped, nothing of the owner's data changed.
pub trait Prepared: Send {
    /// The engine recorded the approval: put the data made ready in its place. The host wrote down
    /// what it is about to do before it answered [`ExtensionHost::prepare`], and finishes it at its
    /// next start when it stops before this runs, or in the middle of it.
    fn commit(self: Box<Self>);
}

pub type PreparedFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Box<dyn Prepared>, String>> + Send + 'a>>;

pub trait ExtensionHost: Send + Sync {
    /// Try the approval on a copy of the data, and hold every other call of this extension until
    /// the result is committed or dropped. The error is told to the owner, who may answer again.
    fn prepare(&self, approval: Approval) -> PreparedFuture<'_>;
}
