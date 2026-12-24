//! The owner's bar of pages: how he arranged them, how each looks and what is new in them. The
//! host keeps it, so that every device of his shows the same one.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// One line of the bar: a page, or a folder of pages. A page is named by its address without
/// `#page/`; one that is not there now keeps its line, and finds it again when it comes back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum AppsItem {
    Folder {
        folder: String,
        name: String,
        pages: Vec<String>,
    },
    Page {
        page: String,
    },
}

/// The icon and the colour the owner chose for a page or a folder, from Bosco's own sets.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppsLook {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Apps {
    /// Of what is kept now: a change names the one it was made on.
    pub revision: String,
    pub items: Vec<AppsItem>,
    pub looks: BTreeMap<String, AppsLook>,
    /// What was kept cannot be read: this is the default bar.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub damaged: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppsWrite {
    pub revision: String,
    pub items: Vec<AppsItem>,
    pub looks: BTreeMap<String, AppsLook>,
}

/// The keys a page showed when the owner last opened it.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppsSeen {
    pub page: String,
    pub keys: Vec<String>,
    /// Which installation of the extension showed them, as its view said.
    pub install: String,
}

/// For each page whose view names what is new, how many of those keys he has not seen.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AppsBadges {
    pub badges: BTreeMap<String, usize>,
}
