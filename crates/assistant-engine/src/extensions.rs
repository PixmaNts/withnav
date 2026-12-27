//! What the engine says of an extension to its host.

use assistant_api::extension::Evidence;
use assistant_core::extension::{Files, Tools};

/// The kind extension versions are stored under.
pub const KIND: &str = "extension";
/// The kind of their proposals.
pub const PROPOSAL: &str = "app";

/// What the owner may answer an app's proposal with, beside [`crate::run_questions::REFUSE`]: put the
/// version shown in service, or take the app away with its data set aside.
pub const APPROVE: &str = "approve";
/// A first version starts empty; with this, it starts with what the trials collected.
pub const APPROVE_TRIED: &str = "approve_tried";
/// A removed app installed again takes its set-aside data back.
pub const APPROVE_KEPT: &str = "approve_kept";
/// A removal whose data is erased.
pub const APPROVE_ERASE: &str = "approve_erase";

/// A version to propose. `files` is `None` to propose that the extension be taken away.
#[derive(Clone, Debug, PartialEq)]
pub struct NewExtension {
    pub id: String,
    pub title: String,
    pub files: Option<Files>,
    /// The tools of MCP servers it may call, as they are now: another declaration is not approved.
    pub tools: Tools,
    /// The digest of the trials' data the owner may start with, frozen before the proposal.
    pub trial: Option<String>,
    /// What it does, or what this version changes, in one sentence for the owner.
    pub sentence: String,
    pub evidence: Evidence,
    /// The answers it offers, the one Bosco advises first.
    pub options: Vec<String>,
    /// The conversation it was proposed in.
    pub conversation: Option<String>,
    /// The set-aside data [`APPROVE_KEPT`] takes back.
    pub aside: Option<String>,
}

/// What an app's proposal holds.
#[derive(Clone, Debug, PartialEq)]
pub struct ProposedExtension {
    pub id: String,
    pub title: String,
    pub version: i64,
    pub base: Option<i64>,
    /// The digest of the version's definition.
    pub hash: String,
    pub options: Vec<String>,
    pub sentence: String,
    pub evidence: Evidence,
    /// `None` for a removal.
    pub files: Option<Files>,
    /// The set-aside data it may take back.
    pub aside: Option<String>,
    pub tools: Tools,
    /// The files of the version it replaces, and the tools it was approved with.
    pub old: Option<Files>,
    pub old_tools: Tools,
}

/// One version of an extension with its files, empty when they are no longer the approved bytes.
#[derive(Clone, Debug, PartialEq)]
pub struct ActiveExtension {
    pub id: String,
    pub version: i64,
    pub hash: String,
    pub files: Files,
    /// The tools of MCP servers it was approved with.
    pub tools: Tools,
}

#[derive(Clone, Debug, PartialEq)]
pub struct KnownExtension {
    pub id: String,
    pub title: String,
    /// The version in service; `None` for one that is only proposed.
    pub version: Option<i64>,
    pub suspended: bool,
    pub reason: Option<String>,
    /// Its open proposal.
    pub proposal: Option<String>,
    /// The build of Bosco its tests last passed with.
    pub checked_with: Option<String>,
}

/// A send the owner is asked about. `press` is the host's own: what he reads and what runs again.
#[derive(Clone, Debug, PartialEq)]
pub struct KeptQuestion {
    pub id: String,
    pub extension: String,
    /// The name of the press that asks, and the digest of what was pressed.
    pub call: String,
    pub what: String,
    pub press: String,
    /// Not yet settled.
    pub waits: bool,
    /// When it is dropped unanswered, RFC 3339; the store sets it, whatever is kept here.
    pub expires_at: String,
}

/// One action of a press, about to leave.
#[derive(Clone, Debug)]
pub struct NewAction {
    pub extension: String,
    pub version: i64,
    pub button: String,
    /// The name of the press, and the digest of what was pressed.
    pub call: String,
    pub what: String,
    /// Where it goes, what the owner's standing word covers of that, and how it was declared.
    pub target: String,
    pub covers: String,
    pub declaration: String,
    /// Everything that is about to leave, as JSON.
    pub content: String,
    /// The owner read this very content and agreed to it.
    pub agreed: bool,
    /// He asked not to be asked again, once this one is answered; with the extension's title and the button's label.
    pub never: Option<(String, String)>,
}

/// Whether an action may leave.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Start {
    /// It is recorded: send it, once.
    Send,
    /// The owner is asked first.
    Ask,
    /// This press already sent one.
    Already,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActionState {
    /// It left, and nobody knows what came of it.
    Unknown,
    Done,
    /// The other side answered that it failed, after receiving it.
    Error,
}

/// What a press is known to have sent.
#[derive(Clone, Debug)]
pub struct ActionMade {
    pub what: String,
    pub target: String,
    pub state: ActionState,
    /// The HTTP status an address answered with.
    pub status: Option<u16>,
}
