//! The files the owner attaches to a conversation. The host stores each one as it came in the
//! persona's own folder, under `pieces-jointes/<date>/`, and the message names that path: the
//! persona then reads it with the tools it already has, under its own rights. The host never
//! opens, converts or runs a file, and its type is not checked for that reason.

use std::io::ErrorKind;
use std::path::Path;

use withnav_harness::session::attachments::files::{FileMark, create_new, remove_exact};

/// The folder of a persona's root that holds what the owner attached.
pub(crate) const FOLDER: &str = "pieces-jointes";

/// Largest accepted file: 20 MB.
pub(crate) const MAX_FILE_BYTES: usize = 20_000_000;

/// Longest stored name before a number is added, well under the 255 bytes file systems accept.
const MAX_NAME_BYTES: usize = 120;

/// Longest extension kept whole when a name is shortened.
const MAX_EXTENSION_BYTES: usize = 16;

/// The name given to a file whose own holds nothing usable.
const UNNAMED: &str = "fichier";

/// Numbered names tried before one that cannot be taken.
const NUMBERED: u32 = 99;

/// A file just stored.
#[derive(Debug, Clone)]
pub(crate) struct Stored {
    /// Relative to the root, with `/` separators.
    pub(crate) path: String,
    /// What tells it from a file that took its place or was written to since.
    pub(crate) mark: FileMark,
}

/// Entries counted before [`used`] gives up on being complete.
const MAX_COUNTED: usize = 20_000;

/// What the owner's attached files take in a persona's folder.
#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Used {
    pub(crate) files: usize,
    pub(crate) bytes: u64,
    /// Everything was counted; otherwise there is at least this much.
    pub(crate) complete: bool,
}

/// What [`FOLDER`] holds in `root`, by the size each entry declares: no file is opened and no
/// link followed. A missing folder holds nothing.
pub(crate) fn used(root: &Path) -> Used {
    let mut used = Used {
        complete: true,
        ..Used::default()
    };
    let mut seen = 0;
    let mut folders = vec![root.join(FOLDER)];
    while let Some(folder) = folders.pop() {
        match std::fs::symlink_metadata(&folder) {
            Ok(entry) if entry.is_dir() => {}
            _ => continue,
        }
        let Ok(entries) = std::fs::read_dir(&folder) else {
            used.complete = false;
            continue;
        };
        for entry in entries {
            seen += 1;
            if seen > MAX_COUNTED {
                used.complete = false;
                return used;
            }
            let Some((entry, meta)) = entry
                .ok()
                .and_then(|e| Some((e.path(), e.metadata().ok()?)))
            else {
                used.complete = false;
                continue;
            };
            if meta.is_dir() {
                folders.push(entry);
            } else if meta.is_file() {
                used.files += 1;
                used.bytes += meta.len();
            }
        }
    }
    used
}

/// Removes the file `stored` describes from `root`; `false`, and nothing removed, when another
/// file or other content is there now.
pub(crate) fn remove(root: &Path, stored: &Stored) -> std::io::Result<bool> {
    let mut parts: Vec<&str> = stored.path.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    remove_exact(root, &parts, name, &stored.mark)
}

/// Stores `bytes` under a new name made from `name` in today's folder (`day`, UTC) of `root`, a
/// resolved path.
pub(crate) fn store(
    root: &Path,
    day: time::Date,
    name: &str,
    bytes: &[u8],
) -> std::io::Result<Stored> {
    let day = day.to_string();
    let name = safe_name(name);
    let (stem, extension) = match name.rfind('.') {
        Some(at) if at > 0 => name.split_at(at),
        _ => (name.as_str(), ""),
    };
    let numbered = (2..=NUMBERED).map(|n| format!("{stem}-{n}{extension}"));
    let unique = std::iter::once_with(|| format!("{stem}-{}{extension}", ulid::Ulid::generate()));
    for name in std::iter::once(name.clone()).chain(numbered).chain(unique) {
        match create_new(root, &[FOLDER, &day], &name, bytes) {
            Ok(mark) => {
                let path = format!("{FOLDER}/{day}/{name}");
                return Ok(Stored { path, mark });
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// A file name that is safe to create, to show and to write in a message, made from the one the
/// browser claims: its last path component, with letters, digits and plain punctuation only.
fn safe_name(claimed: &str) -> String {
    let last = claimed.rsplit(['/', '\\']).next().unwrap_or_default();
    let plain: String = last
        .chars()
        .filter(|c| !invisible(*c))
        .map(|c| match c {
            '\u{300}'..='\u{36f}' | ' ' | '.' | '-' | '_' | '(' | ')' | '+' | ',' | '=' | '@' => c,
            c if c.is_alphanumeric() => c,
            _ => '_',
        })
        .collect();
    // No hidden file, no name a command would read as an option, no end Windows drops.
    let plain = plain
        .trim_start_matches(|c: char| matches!(c, ' ' | '.' | '-' | '\u{300}'..='\u{36f}'))
        .trim_end_matches([' ', '.']);
    let (stem, extension) = match plain.rfind('.') {
        Some(at) if plain.len() - at <= MAX_EXTENSION_BYTES => plain.split_at(at),
        _ => (plain, ""),
    };
    if stem.is_empty() {
        return UNNAMED.to_owned();
    }
    let prefix = if reserved(stem) { "_" } else { "" };
    let mut end = stem
        .len()
        .min(MAX_NAME_BYTES - extension.len() - prefix.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    let stem = stem[..end].trim_end();
    format!("{prefix}{stem}{extension}")
}

/// Control characters, and the ones that hide or reorder what a name shows.
fn invisible(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}'
        )
}

/// A device name on Windows, whatever follows its first dot: a synchronised folder may end there.
fn reserved(stem: &str) -> bool {
    let first = stem.split('.').next().unwrap_or_default().trim_end();
    let first = first.to_ascii_uppercase();
    matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || matches!(
            first.as_bytes(),
            [b'C', b'O', b'M', b'0'..=b'9'] | [b'L', b'P', b'T', b'0'..=b'9']
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn day() -> time::Date {
        time::Date::from_calendar_date(2026, time::Month::December, 5).unwrap()
    }

    #[test]
    fn a_claimed_name_becomes_one_plain_visible_component() {
        for (claimed, stored) in [
            ("Relevé décembre (2).pdf", "Relevé décembre (2).pdf"),
            // As macOS sends it: `e` and a combining accent.
            ("Releve\u{301}.pdf", "Releve\u{301}.pdf"),
            ("..", UNNAMED),
            (".", UNNAMED),
            ("", UNNAMED),
            ("  ", UNNAMED),
            ("../../etc/passwd", "passwd"),
            ("/etc/passwd", "passwd"),
            ("C:\\Users\\moi\\budget.xlsx", "budget.xlsx"),
            ("a\0b\nc.txt", "abc.txt"),
            // Shown right to left, this one would read as an image.
            ("facture\u{202e}gnp.exe", "facturegnp.exe"),
            ("in\u{200b}visible.txt", "invisible.txt"),
            (".bashrc", "bashrc"),
            ("-rf", "rf"),
            ("a`b$(c);d|e'f\".txt", "a_b_(c)_d_e_f_.txt"),
            ("CON", "_CON"),
            ("nul.txt", "_nul.txt"),
            ("com1.tar.gz", "_com1.tar.gz"),
            ("contrat.txt. . ", "contrat.txt"),
        ] {
            assert_eq!(safe_name(claimed), stored, "{claimed:?}");
        }
    }

    #[test]
    fn a_long_name_is_shortened_and_keeps_its_extension() {
        let name = safe_name(&format!("{}.pdf", "é".repeat(4_000)));
        assert!(name.len() <= MAX_NAME_BYTES && name.len() > MAX_NAME_BYTES - 4);
        assert!(name.ends_with("é.pdf"), "{name}");
        let name = safe_name(&format!("a.{}", "x".repeat(4_000)));
        assert_eq!(name.len(), MAX_NAME_BYTES);
    }

    #[cfg(unix)]
    #[test]
    fn two_files_of_the_same_name_are_both_kept() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let mut stored = Vec::new();
        for n in 0..102 {
            stored.push(
                store(&root, day(), "a.tar.gz", n.to_string().as_bytes())
                    .unwrap()
                    .path,
            );
        }
        assert_eq!(stored[0], "pieces-jointes/2026-12-05/a.tar.gz");
        assert_eq!(stored[1], "pieces-jointes/2026-12-05/a.tar-2.gz");
        for (n, path) in stored.iter().enumerate() {
            let text = std::fs::read_to_string(root.join(path)).unwrap();
            assert_eq!(text, n.to_string(), "{path}");
        }
    }
}
