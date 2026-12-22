//! A full disk, named. Whatever fails for it says something else: SQLite answers « disk I/O
//! error » when it cannot grow its shared memory file, and a request ends as an internal error.

use std::path::Path;
use std::time::Duration;

/// Below this much free space, an operation that just failed is taken to have failed for it. It
/// is what one write needs with some margin, far under what new work needs (500 MB).
pub const FULL_BELOW: u64 = 10_000_000;

/// How often a start that waits for room looks again.
const LOOK: Duration = Duration::from_secs(5);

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

/// After a start that failed with `error`: when a full disk is why, says so once and returns as
/// soon as there is room, so that the start is tried again. The service manager would otherwise
/// start the program every few seconds, with the same line each time. Any other error is given
/// back at once.
pub async fn wait_for_room(data_dir: &Path, error: anyhow::Error) -> anyhow::Result<()> {
    let text = format!("{error:#}");
    // An upgrade can need more than what is left when plenty seems free.
    let named = text.contains("disk is full") || text.contains("No space left on device");
    let Some(free) = available(data_dir).filter(|free| named || *free < FULL_BELOW) else {
        return Err(error);
    };
    eprintln!("error: {text}");
    eprintln!(
        "{}; Bosco starts by itself once there is room",
        sentence(data_dir)
    );
    while available(data_dir).is_none_or(|now| now < free.saturating_add(FULL_BELOW)) {
        tokio::time::sleep(LOOK).await;
    }
    eprintln!("there is room on the disk again: starting");
    Ok(())
}
