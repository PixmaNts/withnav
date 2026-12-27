//! What the page and the tools read of an extension: shapes only. The rules of its manifest are
//! `assistant_core::extension`, its life is the engine's, its data the host's.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::display::Display;

/// One input Bosco asks the owner for, or that a button, a person or a workflow gives.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    pub label: String,
    /// `string`, `text`, `number`, `integer`, `boolean`, `date`, `money`, `file` or `choice`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
}

/// Opens a view of the same extension with these inputs. Nothing is written, no model is called.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Open {
    pub view: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub with: Map<String, Value>,
}

/// One button of an extension's display: a tool of the extension, or Bosco's own « Ajouter à mes
/// tâches », which has no label but Bosco's. Never both.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Press {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub with: Map<String, Value>,
    /// The words of the button; the tool's own label without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The inputs the button leaves out: the page asks the owner for them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asks: Vec<Field>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskOffer>,
}

/// A task the owner may add to his own list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskOffer {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<String>,
}

/// One thing an extension may do, in a French sentence Bosco derives from its manifest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ability {
    /// What it is about, for its icon: `risk`, `page`, `today`, `web`, `tool`, `key`, `machine`,
    /// `file`, `data` or `none`.
    pub about: String,
    pub text: String,
    /// It deserves a second look.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub warn: bool,
}

/// One extension the home has, or had proposed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtensionItem {
    pub id: String,
    pub title: String,
    /// `active`, `suspended` or `proposed` (never approved yet).
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
    /// Why it is suspended, in the owner's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Moves each time something was written in its data, when a workflow may write there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written: Option<u64>,
    /// The pending card that proposes, changes or removes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<String>,
    /// Its views that have a place, in the order of the manifest.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub views: Vec<ViewItem>,
    /// Its rendez-vous, in the order of the manifest.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meetings: Vec<MeetingItem>,
    /// The tools that take a file: a drop on its page offers them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drops: Vec<ToolItem>,
}

/// One rendez-vous of an extension in service, as its page shows it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MeetingItem {
    pub name: String,
    pub title: String,
    /// « chaque jour à 07:30 ».
    pub when: String,
    /// « Lu par le modèle … » with the model and provider of today; absent without a model step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default)]
    pub paused: bool,
    /// It may write to him.
    #[serde(default)]
    pub writes: bool,
    /// A run is under way: the page keeps what it showed.
    #[serde(default)]
    pub running: bool,
    /// When the clock starts it next; absent while paused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_at: Option<String>,
    /// When the last run ended, whatever came of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_at: Option<String>,
    /// When a run last published.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    /// What went wrong in the last run, in the owner's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
    /// Collections kept for a next run.
    #[serde(default)]
    pub waiting: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewItem {
    pub name: String,
    pub title: String,
    /// `bar` or `today`.
    pub place: String,
    /// What the manifest proposes for its page in the bar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Not read by itself after a workflow wrote: it reaches outside.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
    /// The extension brings its own page for it; only a view of the bar has one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub html: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolItem {
    pub name: String,
    pub label: String,
    pub description: String,
    pub fields: Vec<Field>,
}

/// A view as it is now.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ViewShown {
    pub version: u64,
    /// The last good display; absent when the view has nothing to show, or never could.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<Display>,
    /// When that display was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// Why the last reading failed, when it did: the display is then an older one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// A short key for each thing the view calls new, when it names any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<Vec<String>>,
    /// What the view gives the extension's own page, beside its display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// One version of an extension, as the owner reads its history.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtensionVersion {
    pub version: u64,
    pub hash: String,
    pub sentence: String,
    /// The state of its card.
    pub state: String,
    pub at: String,
    pub active: bool,
}

/// What is shown of an extension beyond its views.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtensionDetail {
    pub item: ExtensionItem,
    pub abilities: Vec<Ability>,
    /// Its tables and how many rows each holds.
    pub tables: Vec<(String, i64)>,
    pub versions: Vec<ExtensionVersion>,
    /// Copies of the data kept before a change: name and date.
    pub copies: Vec<String>,
    /// Whether he silenced its messages; absent when nothing of it writes to him.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub silenced: Option<bool>,
}

/// The data one removal, or one return of set-aside data, put aside.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AsideItem {
    /// The folder's name: what names it to the other routes.
    pub folder: String,
    pub id: String,
    pub title: String,
    /// When it was put aside, in the owner's zone, without offset.
    pub at: String,
    /// The bytes of the folder, kept copies included.
    pub size: u64,
    pub tables: Vec<(String, i64)>,
    /// The version the data came from, when it was recorded; `title` is then its title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
    /// `active`, `suspended` or `none`: the extension of this id in service now.
    pub state: String,
    /// Why it is suspended, in the owner's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Without one in service: the last approved version Bosco can propose again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back: Option<u64>,
}

/// A display on a card, and where it comes from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shown {
    pub label: String,
    pub view: String,
    /// `real` (his real sources and the trial's data), `blank` (the real sources, nothing of his),
    /// `test` or `empty`.
    pub from: String,
    pub display: Display,
}

/// One thing an answer does to the data of an extension, in a French sentence Bosco derives from
/// the data itself.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DataChange {
    pub text: String,
    /// The first of the rows the sentence counts, one line each: the owner's data, not Bosco's words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<String>,
    /// Something goes or changes, or Bosco could not tell.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub warn: bool,
}

/// What an answer does to the data of an extension, what goes first. The page and Telegram write
/// all of it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DataEffect {
    pub title: String,
    pub changes: Vec<DataChange>,
    /// Of every row that goes or changes, those not shown included, and of every count of his rows
    /// that the card shows: an approval that would do something else is refused. Absent when the
    /// card says neither.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
}

/// What a card of an extension shows beyond the change itself. Written by Bosco when the version is
/// proposed, bound to the card by its digest.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    pub shows: Vec<Shown>,
    /// The titles of the tests that passed.
    pub tests: Vec<String>,
    /// The titles of the tests that ran and assert nothing: never counted as passed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unproven: Vec<String>,
    /// The rows a first version brings by itself, what a new version or a return changes in the
    /// data he has, or what a removal does with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<DataEffect>,
    /// What came of running each rendez-vous once in the trial, one sentence each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rehearsals: Vec<String>,
    /// The totals an owner can check, as the views gave them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub totals: Vec<String>,
    /// The trials left data in its tables: the card offers to start with it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tried: bool,
    /// Some of that data was typed by the model for a trial: it is not the owner's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub made_up: bool,
    /// The sites and tools that were not joined with his data, because he has not approved them
    /// yet: his page was drawn without them, and a `blank` one with them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub withheld: Vec<String>,
    /// The secrets it names that Bosco does not hold yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_secrets: Vec<String>,
}

/// One file of a proposed version beside the one it replaces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileChange {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old: Option<String>,
}

/// The whole card of an extension: what an approval activates and what the owner needs to decide.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtensionCard {
    pub card_id: String,
    pub id: String,
    pub title: String,
    pub version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_version: Option<u64>,
    pub sentence: String,
    /// The card takes the extension away.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removal: bool,
    /// The card puts data set aside back in place; the extension itself does not change.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restores: bool,
    pub abilities: Vec<Ability>,
    /// For a change: the rights it adds and the ones it gives up.
    pub added: Vec<String>,
    pub dropped: Vec<String>,
    pub evidence: Evidence,
    pub files: Vec<FileChange>,
}

/// What a button is about to send outside, asked before it leaves.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SendAsk {
    /// Names this question: the answer holds for it alone.
    pub id: String,
    pub extension: String,
    pub button: String,
    /// Where it goes, in the owner's words.
    pub target: String,
    /// Everything that leaves.
    pub fields: Vec<SendField>,
    /// For a request of the extension's own, what `target` and `fields` do not tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<SendRequest>,
    /// His answer to the question before could not serve: nothing left.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed: bool,
    /// Why it can no longer be sent, in Bosco's words: what came of it, or a file no longer held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SendField {
    pub name: String,
    pub value: String,
    /// The value is not a text: it is written as JSON.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub data: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SendRequest {
    /// The declared method and address a standing word would cover.
    pub covers: String,
    /// The headers that carry a secret of his; never its value.
    pub secrets: Vec<SendSecret>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SendSecret {
    pub header: String,
    pub secret: String,
    /// The fixed text the extension writes around it.
    pub before: String,
    pub after: String,
}

/// A button that sends without asking, by the owner's word.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ExtensionWaiver {
    pub id: i64,
    pub extension_id: String,
    pub title: String,
    pub button: String,
    pub target: String,
    pub granted_at: i64,
}
