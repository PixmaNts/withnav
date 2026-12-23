//! Browser credentials (`browser.db`) from async handlers: each operation opens the pairing store
//! on a blocking thread, so SQLite never blocks the async workers.

use std::path::PathBuf;

use crate::pairing::PairingStore;

/// The credential store could not be opened or the operation failed; logged without details,
/// which could hold a secret.
pub(crate) struct BrowserError;

pub(crate) async fn browser_operation<T: Send + 'static>(
    path: PathBuf,
    operation: impl FnOnce(&mut PairingStore) -> anyhow::Result<T> + Send + 'static,
) -> Result<T, BrowserError> {
    match tokio::task::spawn_blocking(move || operation(&mut PairingStore::open(&path)?)).await {
        Ok(Ok(value)) => Ok(value),
        // Not what failed, which could hold a secret; a full disk is named by the response's own
        // line (`name_full_disk`).
        _ => {
            tracing::error!("browser credential operation failed");
            Err(BrowserError)
        }
    }
}
