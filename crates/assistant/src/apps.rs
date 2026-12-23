//! The owner's bar of pages, in `data/apps.json`, and the keys he has seen of each, in
//! `data/apps-seen.json`. Both are plain files of the data folder, so a backup holds them.
//!
//! The two are apart so that opening a page never makes another device's arrangement stale. A
//! file that cannot be read gives the default bar and never stops Bosco.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use assistant_api::apps::{Apps, AppsItem, AppsLook, AppsSeen, AppsWrite};
use assistant_core::extension::look;
use serde::{Deserialize, Serialize};

use crate::settings::{revision_of, write_private};

const LAYOUT_FILE: &str = "apps.json";
const SEEN_FILE: &str = "apps-seen.json";
/// The most keys a page names, and the most characters of one.
const KEYS: usize = 200;
const KEY_CHARS: usize = 80;
/// Far more pages and folders than one owner arranges: a bound on what a request may store.
const ENTRIES: usize = 500;
/// A page is `<extension>/<view>` or a kept answer's id.
const PAGE_CHARS: usize = 120;
const NAME_CHARS: usize = 40;

/// One change at a time: the revision read is the one replaced.
static ONE: Mutex<()> = Mutex::new(());

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Layout {
    items: Vec<AppsItem>,
    looks: BTreeMap<String, AppsLook>,
}

#[derive(Debug)]
pub(crate) enum Written {
    Applied(Apps),
    /// Another device changed it since this one read it.
    Stale,
    Refused(&'static str),
}

/// Keys as they are kept: each once, short, at most [`KEYS`].
pub(crate) fn keys<'a>(all: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut met = BTreeSet::new();
    all.into_iter()
        .map(|key| key.chars().take(KEY_CHARS).collect::<String>())
        .filter(|key| !key.is_empty() && met.insert(key.clone()))
        .take(KEYS)
        .collect()
}

fn bytes(file: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(file) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", file.display())),
    }
}

/// Why this cannot be a bar: one page stands in one place, a folder holds pages only.
fn refusal(layout: &Layout) -> Option<&'static str> {
    let page = |page: &str| !page.is_empty() && page.chars().count() <= PAGE_CHARS;
    let (mut pages, mut folders) = (Vec::new(), Vec::new());
    for item in &layout.items {
        match item {
            AppsItem::Page { page } => pages.push(page),
            AppsItem::Folder {
                folder,
                name,
                pages: held,
            } => {
                if name.trim().is_empty() || name.chars().count() > NAME_CHARS {
                    return Some("a folder's name is 1 to 40 characters");
                }
                folders.push(folder);
                pages.extend(held);
            }
        }
    }
    let distinct = |all: &[&String]| all.iter().collect::<BTreeSet<_>>().len() == all.len();
    if pages.len() + folders.len() > ENTRIES || layout.looks.len() > ENTRIES {
        return Some("too many pages");
    }
    if !pages.iter().all(|id| page(id)) || !folders.iter().all(|id| page(id)) {
        return Some("a page or a folder has no name");
    }
    if !distinct(&pages) || !distinct(&folders) {
        return Some("a page or a folder is there twice");
    }
    let known = |value: &Option<String>, set: &[&str]| {
        value.as_deref().is_none_or(|value| set.contains(&value))
    };
    let looks = layout.looks.iter().all(|(id, chosen)| {
        page(id) && known(&chosen.icon, &look::ICONS) && known(&chosen.color, &look::COLORS)
    });
    (!looks).then_some("an icon or a colour that is not Bosco's")
}

fn parse(bytes: &[u8]) -> Option<Layout> {
    let layout: Layout = serde_json::from_slice(bytes).ok()?;
    refusal(&layout).is_none().then_some(layout)
}

pub(crate) fn read(data: &Path) -> Result<Apps, String> {
    let kept = bytes(&data.join(LAYOUT_FILE))?;
    let layout = kept.as_deref().map(parse);
    let damaged = matches!(layout, Some(None));
    let layout = layout.flatten().unwrap_or_default();
    Ok(Apps {
        revision: revision_of(kept.as_deref(), None),
        items: layout.items,
        looks: layout.looks,
        damaged,
    })
}

/// Replaces the bar at the revision it was read. A damaged file is kept aside before it is
/// replaced: it may hold folders he wants back.
pub(crate) fn write(data: &Path, write: AppsWrite) -> Result<Written, String> {
    let layout = Layout {
        items: write.items,
        looks: write.looks,
    };
    if let Some(why) = refusal(&layout) {
        return Ok(Written::Refused(why));
    }
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let file = data.join(LAYOUT_FILE);
    let kept = bytes(&file)?;
    if revision_of(kept.as_deref(), None) != write.revision {
        return Ok(Written::Stale);
    }
    if let Some(old) = kept.filter(|old| parse(old).is_none()) {
        write_private(&data.join(format!("{LAYOUT_FILE}.damaged")), &old)?;
    }
    let text = serde_json::to_vec_pretty(&layout).map_err(|error| error.to_string())?;
    write_private(&file, &text)?;
    read(data).map(Written::Applied)
}

/// The keys seen of each page. Unreadable, nothing counts as seen: a badge too many, never one
/// that hides.
pub(crate) fn seen(data: &Path) -> BTreeMap<String, Vec<String>> {
    bytes(&data.join(SEEN_FILE))
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Keeps what a page showed at its last opening; `false` for a page no one can have.
pub(crate) fn mark_seen(data: &Path, opened: &AppsSeen) -> Result<bool, String> {
    if opened.page.is_empty() || opened.page.chars().count() > PAGE_CHARS {
        return Ok(false);
    }
    let new = keys(opened.keys.iter().map(String::as_str));
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = seen(data);
    if all.get(&opened.page) == Some(&new) {
        return Ok(true);
    }
    if all.len() >= ENTRIES && !all.contains_key(&opened.page) {
        all.clear();
    }
    all.insert(opened.page.clone(), new);
    let text = serde_json::to_vec(&all).map_err(|error| error.to_string())?;
    write_private(&data.join(SEEN_FILE), &text)?;
    Ok(true)
}
