//! The owner's bar of pages, in `data/apps.json`, and the keys he has seen of each, in
//! `data/apps-seen.json`. Both are plain files of the data folder, so a backup holds them.
//!
//! The two are apart so that opening a page never makes another device's arrangement stale. A
//! file that cannot be read, or is larger than anything Bosco writes, gives the default bar and
//! never stops Bosco.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use assistant_api::apps::{Apps, AppsItem, AppsLook, AppsSeen, AppsWrite};
use assistant_core::extension::look;
use serde::{Deserialize, Serialize};

use crate::private_file::write_private;
use crate::settings::revision_of;

const LAYOUT_FILE: &str = "apps.json";
const SEEN_FILE: &str = "apps-seen.json";
/// The most keys a page names, and the most characters of one.
const KEYS: usize = 200;
const KEY_CHARS: usize = 80;
/// The most bytes of each file: what is larger is not read into memory.
const LAYOUT_BYTES: usize = 1 << 20;
const SEEN_BYTES: usize = 8 << 20;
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

type Seen = BTreeMap<String, Vec<String>>;

/// One short name of a thing a page calls new.
pub(crate) fn is_key(key: &str) -> bool {
    !key.is_empty() && key.chars().count() <= KEY_CHARS
}

/// Keys as they are kept: each once, short, at most [`KEYS`].
pub(crate) fn keys<'a>(all: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut met = BTreeSet::new();
    all.into_iter()
        .filter(|key| is_key(key) && met.insert(*key))
        .take(KEYS)
        .map(str::to_owned)
        .collect()
}

enum Kept {
    Absent,
    Bytes(Vec<u8>),
    /// Its size.
    TooLarge(u64),
}

fn kept(file: &Path, most: usize) -> Result<Kept, String> {
    let failed = |error: std::io::Error| format!("{}: {error}", file.display());
    let open = match std::fs::File::open(file) {
        Ok(open) => open,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Kept::Absent),
        Err(error) => return Err(failed(error)),
    };
    let size = open.metadata().map_err(failed)?.len();
    let mut bytes = Vec::new();
    open.take(most as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    Ok(if bytes.len() > most {
        Kept::TooLarge(size)
    } else {
        Kept::Bytes(bytes)
    })
}

/// Keeps what cannot be read, `file.damaged`, before something takes its place.
fn set_aside(file: &Path, old: &Kept) -> Result<(), String> {
    let mut aside = file.as_os_str().to_owned();
    aside.push(".damaged");
    match old {
        Kept::Absent => Ok(()),
        Kept::Bytes(bytes) => write_private(Path::new(&aside), bytes),
        Kept::TooLarge(_) => {
            std::fs::rename(file, aside).map_err(|error| format!("{}: {error}", file.display()))
        }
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
    // A folder and a page share one set of names: a look is chosen for a name.
    let all: Vec<&String> = pages.iter().chain(&folders).copied().collect();
    if !distinct(&all) {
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

fn layout_of(kept: &Kept) -> Option<Layout> {
    match kept {
        Kept::Absent => Some(Layout::default()),
        Kept::Bytes(bytes) => parse(bytes),
        Kept::TooLarge(_) => None,
    }
}

fn revision(kept: &Kept) -> String {
    match kept {
        Kept::Absent => revision_of(None, None),
        Kept::Bytes(bytes) => revision_of(Some(bytes), None),
        Kept::TooLarge(size) => revision_of(Some(format!("too large: {size}").as_bytes()), None),
    }
}

pub(crate) fn read(data: &Path) -> Result<Apps, String> {
    let kept = kept(&data.join(LAYOUT_FILE), LAYOUT_BYTES)?;
    let layout = layout_of(&kept);
    let damaged = layout.is_none();
    let layout = layout.unwrap_or_default();
    Ok(Apps {
        revision: revision(&kept),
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
    let text = serde_json::to_vec_pretty(&layout).map_err(|error| error.to_string())?;
    if text.len() > LAYOUT_BYTES {
        return Ok(Written::Refused("too many pages"));
    }
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let file = data.join(LAYOUT_FILE);
    let old = kept(&file, LAYOUT_BYTES)?;
    if revision(&old) != write.revision {
        return Ok(Written::Stale);
    }
    if layout_of(&old).is_none() {
        set_aside(&file, &old)?;
    }
    write_private(&file, &text)?;
    read(data).map(Written::Applied)
}

/// The keys seen as `kept` holds them; `None` when it is not what Bosco writes.
fn seen_of(kept: &Kept) -> Option<Seen> {
    let bytes = match kept {
        Kept::Absent => return Some(Seen::new()),
        Kept::Bytes(bytes) => bytes,
        Kept::TooLarge(_) => return None,
    };
    let seen: Seen = serde_json::from_slice(bytes).ok()?;
    let sound = |(page, new): (&String, &Vec<String>)| {
        page.chars().count() <= PAGE_CHARS && keys(new.iter().map(String::as_str)) == *new
    };
    (seen.len() <= ENTRIES && seen.iter().all(sound)).then_some(seen)
}

/// The keys seen of each page. Unreadable, nothing counts as seen: a badge too many, never one
/// that hides.
pub(crate) fn seen(data: &Path) -> Seen {
    kept(&data.join(SEEN_FILE), SEEN_BYTES)
        .ok()
        .and_then(|kept| seen_of(&kept))
        .unwrap_or_default()
}

fn encoded(seen: &Seen) -> Result<Vec<u8>, String> {
    serde_json::to_vec(seen).map_err(|error| error.to_string())
}

/// Keeps what a page showed at its last opening; `false` for a page no one can have. `there` names
/// the pages that exist, asked only when something must be forgotten; `None` when unknown.
pub(crate) fn mark_seen(
    data: &Path,
    opened: &AppsSeen,
    there: impl FnOnce() -> Option<BTreeSet<String>>,
) -> Result<bool, String> {
    if opened.page.is_empty() || opened.page.chars().count() > PAGE_CHARS {
        return Ok(false);
    }
    let new = keys(opened.keys.iter().map(String::as_str));
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let file = data.join(SEEN_FILE);
    let old = kept(&file, SEEN_BYTES)?;
    let read = seen_of(&old);
    if read.is_none() {
        set_aside(&file, &old)?;
    }
    let mut all = read.unwrap_or_default();
    if all.get(&opened.page) == Some(&new) {
        return Ok(true);
    }
    all.insert(opened.page.clone(), new);
    let mut text = encoded(&all)?;
    if all.len() > ENTRIES || text.len() > SEEN_BYTES {
        if let Some(there) = there() {
            all.retain(|page, _| there.contains(page) || *page == opened.page);
        }
        text = encoded(&all)?;
        while all.len() > 1 && (all.len() > ENTRIES || text.len() > SEEN_BYTES) {
            let other = all.keys().find(|page| **page != opened.page).cloned();
            all.remove(&other.unwrap_or_default());
            text = encoded(&all)?;
        }
    }
    write_private(&file, &text)?;
    Ok(true)
}

/// Forgets what was seen of an extension that is gone: one installed later under its name starts
/// with everything new.
pub(crate) fn forget(data: &Path, extension: &str) -> Result<(), String> {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = seen(data);
    let before = all.len();
    let its = format!("{extension}/");
    all.retain(|page, _| !page.starts_with(&its));
    if all.len() == before {
        return Ok(());
    }
    write_private(&data.join(SEEN_FILE), &encoded(&all)?)
}
