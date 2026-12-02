//! Durable, single-use browser pairing and revocable browser sessions.

use std::{path::Path, time::Duration};

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};

/// Lifetime of a pairing code in milliseconds.
pub const CODE_TTL: i64 = 5 * 60 * 1000;
/// Lifetime of a browser session in milliseconds.
pub const SESSION_TTL: i64 = 30 * 24 * 60 * 60 * 1000;

/// A SQLite connection to the per-home credential database.
pub struct PairingStore(Connection);

impl PairingStore {
    /// Open or initialize the browser credential database.
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS pairing_codes (hash TEXT PRIMARY KEY, expires_at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS browser_sessions (hash TEXT PRIMARY KEY, created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL);",
        )?;
        Ok(Self(db))
    }

    /// Mint a code and keep at most 16 pending codes.
    pub fn mint_code(&mut self, now: i64) -> anyhow::Result<String> {
        let code = secret()?;
        let tx = self.write()?;
        prune(&tx, now)?;
        tx.execute(
            "INSERT INTO pairing_codes VALUES (?1, ?2)",
            params![hash(&code), now.saturating_add(CODE_TTL)],
        )?;
        tx.execute_batch(
            "DELETE FROM pairing_codes WHERE rowid IN (
            SELECT rowid FROM pairing_codes ORDER BY expires_at DESC, rowid DESC LIMIT -1 OFFSET 16
        );",
        )?;
        tx.commit()?;
        Ok(code)
    }

    /// Consume a live code and create a session in one transaction.
    pub fn exchange(&mut self, code: &str, now: i64) -> anyhow::Result<Option<(String, i64)>> {
        let tx = self.write()?;
        prune(&tx, now)?;
        if tx.execute("DELETE FROM pairing_codes WHERE hash = ?1", [hash(code)])? == 0 {
            tx.commit()?;
            return Ok(None);
        }
        let session = secret()?;
        let expires_at = now.saturating_add(SESSION_TTL);
        tx.execute(
            "INSERT INTO browser_sessions VALUES (?1, ?2, ?3)",
            params![hash(&session), now, expires_at],
        )?;
        tx.execute_batch("DELETE FROM browser_sessions WHERE rowid IN (
            SELECT rowid FROM browser_sessions ORDER BY created_at DESC, rowid DESC LIMIT -1 OFFSET 64
        );")?;
        tx.commit()?;
        Ok(Some((session, expires_at)))
    }

    /// Check whether a session is still valid at the given time.
    pub fn session_valid(&self, secret: &str, now: i64) -> anyhow::Result<bool> {
        Ok(self.session_expiry(secret, now)?.is_some())
    }

    pub(crate) fn session_expiry(&self, secret: &str, now: i64) -> anyhow::Result<Option<i64>> {
        Ok(self
            .0
            .query_row(
                "SELECT expires_at FROM browser_sessions WHERE hash = ?1 AND expires_at > ?2",
                params![hash(secret), now],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Remove one session, returning whether it existed.
    pub fn revoke(&self, secret: &str) -> anyhow::Result<bool> {
        Ok(self.0.execute(
            "DELETE FROM browser_sessions WHERE hash = ?1",
            [hash(secret)],
        )? != 0)
    }

    /// Remove all sessions and pending codes, returning the total removed.
    pub fn revoke_all(&mut self) -> anyhow::Result<usize> {
        self.clear().map(|(sessions, codes)| sessions + codes)
    }

    /// Remove all credentials and return separate (session, code) counts for the CLI.
    pub fn clear(&mut self) -> anyhow::Result<(usize, usize)> {
        let tx = self.write()?;
        let sessions = tx.execute("DELETE FROM browser_sessions", [])?;
        let codes = tx.execute("DELETE FROM pairing_codes", [])?;
        tx.commit()?;
        Ok((sessions, codes))
    }

    fn write(&mut self) -> rusqlite::Result<Transaction<'_>> {
        self.0
            .transaction_with_behavior(TransactionBehavior::Immediate)
    }
}

fn prune(tx: &Transaction<'_>, now: i64) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM pairing_codes WHERE expires_at <= ?1", [now])?;
    tx.execute("DELETE FROM browser_sessions WHERE expires_at <= ?1", [now])?;
    Ok(())
}

fn secret() -> anyhow::Result<String> {
    let mut bytes = [0; 32];
    getrandom::getrandom(&mut bytes)
        .map_err(|error| anyhow::anyhow!("credential randomness unavailable: {error}"))?;
    Ok(hex::encode(bytes))
}

fn hash(secret: &str) -> String {
    // Indexed lookups compare digests, so comparison timing does not expose a secret prefix.
    hex::encode(Sha256::digest(secret.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, PairingStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = PairingStore::open(&dir.path().join("browser.db")).unwrap();
        (dir, store)
    }

    #[test]
    fn code_is_single_use_across_connections() {
        let (dir, mut store) = setup();
        let code = store.mint_code(10).unwrap();
        assert!(store.exchange(&code, 11).unwrap().is_some());
        let mut other = PairingStore::open(&dir.path().join("browser.db")).unwrap();
        assert!(other.exchange(&code, 11).unwrap().is_none());
    }

    #[test]
    fn code_expires_after_five_minutes() {
        let (_dir, mut store) = setup();
        let code = store.mint_code(10).unwrap();
        assert!(store.exchange(&code, 10 + CODE_TTL + 1).unwrap().is_none());
    }

    #[test]
    fn session_expires_at_thirty_days() {
        let (_dir, mut store) = setup();
        let code = store.mint_code(10).unwrap();
        let (session, expires) = store.exchange(&code, 11).unwrap().unwrap();
        assert_eq!(expires, 11 + SESSION_TTL);
        assert!(store.session_valid(&session, expires - 1).unwrap());
        assert!(!store.session_valid(&session, expires).unwrap());
    }

    #[test]
    fn revoke_all_removes_sessions_and_codes() {
        let (_dir, mut store) = setup();
        let code = store.mint_code(10).unwrap();
        let (session, _) = store.exchange(&code, 11).unwrap().unwrap();
        let pending = store.mint_code(12).unwrap();
        assert_eq!(store.revoke_all().unwrap(), 2);
        assert!(!store.session_valid(&session, 13).unwrap());
        assert!(store.exchange(&pending, 13).unwrap().is_none());
    }
}
