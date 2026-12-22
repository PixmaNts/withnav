//! A full disk, named. Whatever fails for it says something else: SQLite answers « disk I/O
//! error » when it cannot grow its shared memory file, and a request ends as an internal error.

use std::path::Path;

/// Below this much free space, an operation that just failed is taken to have failed for it. It
/// is what one write needs with some margin, far under what new work needs (500 MB).
pub const FULL_BELOW: u64 = 10_000_000;

/// The free bytes of the disk that holds `path`, or its nearest folder that exists. `None` when
/// they cannot be read.
fn available(path: &Path) -> Option<u64> {
    let existing = path.ancestors().find(|folder| folder.exists())?;
    assistant_engine::available_bytes(existing).ok()
}

/// Whether the disk that holds `path` has less than `below` bytes free.
pub fn is_full(path: &Path, below: u64) -> bool {
    available(path).is_some_and(|free| free < below)
}

/// The sentence of the journal for the disk that holds `path`.
pub fn sentence(path: &Path) -> String {
    format!(
        "the disk that holds {} is full: free some space on it",
        path.display()
    )
}

/// `error`, which ended a start, with the sentence that names the disk when a full disk is why.
/// Little room is not a reason by itself: a missing token or a port in use fails all the same.
pub fn name_in(data_dir: &Path, error: anyhow::Error) -> anyhow::Error {
    let text = format!("{error:#}");
    let full = text.contains("disk is full")
        || text.contains("No space left on device")
        || (text.contains("disk I/O error") && is_full(data_dir, FULL_BELOW));
    if full {
        anyhow::anyhow!("{} ({text})", sentence(data_dir))
    } else {
        error
    }
}
