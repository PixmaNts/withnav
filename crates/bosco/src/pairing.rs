//! Durable, single-use browser pairing, revocable browser sessions, and the optional account a
//! browser may sign in with ([`account`]), and the optional provider it may sign in at
//! ([`provider`]).

use std::{net::IpAddr, path::Path, time::Duration};

use rusqlite::{
    Connection, OptionalExtension, Transaction, TransactionBehavior, params,
    types::{FromSql, FromSqlError, FromSqlResult, ValueRef},
};
use sha2::{Digest, Sha256};

mod account;
mod provider;

pub use account::{Access, Account, AccountChange, Proof, REPLACE_TTL};
pub use provider::Provider;

/// Lifetime of a pairing code in milliseconds.
pub const CODE_TTL: i64 = 5 * 60 * 1000;
/// Lifetime of a browser session in milliseconds.
pub const SESSION_TTL: i64 = 30 * 24 * 60 * 60 * 1000;
/// How old a browser's recorded last use may be before a request writes it again: the page asks
/// for several things a second, and each must not become a write.
const LAST_USE_STEP: i64 = 5 * 60 * 1000;

/// How a browser session was opened. A new way to sign in adds its variant here and opens its
/// session through [`open_session`], which lists, limits and revokes it like the others.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Opening {
    /// A link the command line printed.
    TerminalLink,
    /// A link made by a browser already connected.
    BrowserLink,
    Password,
    /// The identity linked at the owner's OpenID Connect provider.
    Oidc,
}

impl Opening {
    const ALL: [Self; 4] = [
        Self::TerminalLink,
        Self::BrowserLink,
        Self::Password,
        Self::Oidc,
    ];

    /// The word stored in `browser.db` and given by the API.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TerminalLink => "terminal_link",
            Self::BrowserLink => "browser_link",
            Self::Password => "password",
            Self::Oidc => "oidc",
        }
    }
}

impl FromSql for Opening {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let word = value.as_str()?;
        Self::ALL
            .into_iter()
            .find(|way| way.as_str() == word)
            .ok_or(FromSqlError::InvalidType)
    }
}

/// One paired browser, without its secret or the stored hash of it.
#[derive(Clone, Debug)]
pub struct Device {
    /// Random, made for the list alone.
    pub id: String,
    /// `None` for a browser not recognised.
    pub name: Option<String>,
    pub paired_at: i64,
    pub last_used_at: i64,
    pub expires_at: i64,
    pub current: bool,
    pub opened_with: Opening,
    /// The client address it was opened from, and the one it was last seen at, written together with
    /// `last_used_at`; `None` where no address was known.
    pub opened_from: Option<String>,
    pub last_from: Option<String>,
}

/// What is kept of the browser a session is opened for.
#[derive(Clone, Debug, Default)]
pub struct Newcomer {
    pub name: Option<String>,
    pub address: Option<IpAddr>,
}

/// A pairing code just minted from the page.
pub struct Link {
    pub id: String,
    pub code: String,
    pub expires_at: i64,
}

/// What became of a browser's request for a link.
pub enum Minted {
    Link(Link),
    /// Every place is held by a code the command line printed, which a browser may not evict.
    Full,
}

/// A pairing code not used yet.
#[derive(Clone, Debug)]
pub struct PendingLink {
    pub id: String,
    pub expires_at: i64,
}

/// Every paired browser and pending link.
pub struct Listing {
    pub devices: Vec<Device>,
    pub links: Vec<PendingLink>,
}

/// What became of a request to disconnect one browser.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Disconnected {
    Done,
    /// The browser asking: it signs out instead.
    Current,
    Unknown,
}

/// A SQLite connection to the per-home credential database.
pub struct PairingStore(Connection);

impl PairingStore {
    /// Open or initialize the browser credential database.
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        // Disconnecting a browser takes the links it minted with it.
        db.pragma_update(None, "foreign_keys", true)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS sessions (
                 hash TEXT PRIMARY KEY, id TEXT NOT NULL UNIQUE, name TEXT,
                 opened_with TEXT NOT NULL, right_used INTEGER NOT NULL DEFAULT 0,
                 opened_from TEXT, last_from TEXT,
                 created_at INTEGER NOT NULL, last_used_at INTEGER NOT NULL,
                 expires_at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS links (
                 hash TEXT PRIMARY KEY, id TEXT NOT NULL UNIQUE,
                 minted_by TEXT REFERENCES sessions (hash) ON DELETE CASCADE,
                 expires_at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS password_account (id INTEGER PRIMARY KEY CHECK (id = 1), email TEXT NOT NULL, hash TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS oidc_provider (id INTEGER PRIMARY KEY CHECK (id = 1), issuer TEXT NOT NULL, client_id TEXT NOT NULL, name TEXT, subject TEXT);",
        )?;
        Ok(Self(db))
    }

    /// Mint a code and keep at most 16 pending codes.
    pub fn mint_code(&mut self, now: i64) -> anyhow::Result<String> {
        let tx = self.write()?;
        let link = mint(&tx, None, now)?;
        tx.commit()?;
        Ok(link.code)
    }

    /// Mint a code for the browser holding `session`; `None` once that session is revoked, so
    /// that a request already past its credential check leaves no link behind.
    pub fn mint_link(&mut self, session: &str, now: i64) -> anyhow::Result<Option<Minted>> {
        let session = hash(session);
        let tx = self.write()?;
        if !live(&tx, &session, now)? {
            return Ok(None);
        }
        let link = mint(&tx, Some(&session), now)?;
        let kept: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM links WHERE hash = ?1)",
            [hash(&link.code)],
            |row| row.get(0),
        )?;
        tx.commit()?;
        Ok(Some(if kept {
            Minted::Link(link)
        } else {
            Minted::Full
        }))
    }

    /// Cancel a pending code by its listed identifier, returning whether there was one; `None`
    /// once `session` is revoked.
    pub fn cancel_link(
        &mut self,
        session: &str,
        id: &str,
        now: i64,
    ) -> anyhow::Result<Option<bool>> {
        let tx = self.write()?;
        if !live(&tx, &hash(session), now)? {
            return Ok(None);
        }
        prune(&tx, now)?;
        let cancelled = tx.execute("DELETE FROM links WHERE id = ?1", [id])? != 0;
        tx.commit()?;
        Ok(Some(cancelled))
    }

    /// Consume a live code and create a session in one transaction. A code minted by a browser is
    /// live only while that browser is paired.
    pub fn exchange(&mut self, code: &str, now: i64) -> anyhow::Result<Option<(String, i64)>> {
        self.exchange_for(code, &Newcomer::default(), now)
    }

    /// [`Self::exchange`] for `browser`, as it will be listed.
    pub fn exchange_for(
        &mut self,
        code: &str,
        browser: &Newcomer,
        now: i64,
    ) -> anyhow::Result<Option<(String, i64)>> {
        let tx = self.write()?;
        prune(&tx, now)?;
        // A code no browser minted was printed by the command line.
        let by_browser: Option<bool> = tx
            .query_row(
                "DELETE FROM links WHERE hash = ?1 RETURNING minted_by IS NOT NULL",
                [hash(code)],
                |row| row.get(0),
            )
            .optional()?;
        let Some(by_browser) = by_browser else {
            tx.commit()?;
            return Ok(None);
        };
        let opening = if by_browser {
            Opening::BrowserLink
        } else {
            Opening::TerminalLink
        };
        let opened = open_session(&tx, browser, opening, now)?;
        tx.commit()?;
        Ok(Some(opened))
    }

    /// The paired browsers, the one holding `session` first, then the most recently paired, and
    /// the pending links; `None` once that session is revoked.
    pub fn list(&mut self, session: &str, now: i64) -> anyhow::Result<Option<Listing>> {
        let session = hash(session);
        let tx = self.write()?;
        if !live(&tx, &session, now)? {
            return Ok(None);
        }
        prune(&tx, now)?;
        let devices = tx
            .prepare(
                "SELECT id, name, created_at, last_used_at, expires_at, hash = ?1, opened_with,
                        opened_from, last_from
                 FROM sessions ORDER BY hash = ?1 DESC, created_at DESC, rowid DESC",
            )?
            .query_map([&session], |row| {
                Ok(Device {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    paired_at: row.get(2)?,
                    last_used_at: row.get(3)?,
                    expires_at: row.get(4)?,
                    current: row.get(5)?,
                    opened_with: row.get(6)?,
                    opened_from: row.get(7)?,
                    last_from: row.get(8)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        let links = tx
            .prepare("SELECT id, expires_at FROM links ORDER BY expires_at DESC, rowid DESC")?
            .query_map([], |row| {
                Ok(PendingLink {
                    id: row.get(0)?,
                    expires_at: row.get(1)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        tx.commit()?;
        Ok(Some(Listing { devices, links }))
    }

    /// Disconnect the browser listed as `id` and cancel the links it minted; `None` once
    /// `session`, the browser asking, is revoked.
    pub fn disconnect(
        &mut self,
        session: &str,
        id: &str,
        now: i64,
    ) -> anyhow::Result<Option<Disconnected>> {
        let session = hash(session);
        let tx = self.write()?;
        if !live(&tx, &session, now)? {
            return Ok(None);
        }
        let target: Option<String> = tx
            .query_row("SELECT hash FROM sessions WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        let Some(target) = target else {
            return Ok(Some(Disconnected::Unknown));
        };
        if target == session {
            return Ok(Some(Disconnected::Current));
        }
        tx.execute("DELETE FROM sessions WHERE hash = ?1", [target])?;
        tx.commit()?;
        Ok(Some(Disconnected::Done))
    }

    /// Disconnect every browser but the one holding `session` and cancel every pending code,
    /// whoever minted it; returns the (sessions, codes) removed, `None` once `session` is revoked.
    pub fn disconnect_others(
        &mut self,
        session: &str,
        now: i64,
    ) -> anyhow::Result<Option<(usize, usize)>> {
        let session = hash(session);
        let tx = self.write()?;
        if !live(&tx, &session, now)? {
            return Ok(None);
        }
        let removed = remove_others(&tx, &session, now)?;
        tx.commit()?;
        Ok(Some(removed))
    }

    /// Record that the browser holding `secret` is in use from `address`, unless that was done in the
    /// last five minutes. Waits for no other writer: the caller's request matters more than this date.
    pub(crate) fn touch(
        &self,
        secret: &str,
        address: Option<IpAddr>,
        now: i64,
    ) -> anyhow::Result<()> {
        let hash = hash(secret);
        let recent = self
            .0
            .query_row(
                "SELECT 1 FROM sessions WHERE hash = ?1 AND last_used_at BETWEEN ?2 AND ?3",
                params![hash, now.saturating_sub(LAST_USE_STEP), now],
                |_| Ok(()),
            )
            .optional()?;
        if recent.is_some() {
            return Ok(());
        }
        self.0.busy_timeout(Duration::ZERO)?;
        self.0.execute(
            "UPDATE sessions SET last_used_at = ?2, last_from = ?3 WHERE hash = ?1",
            params![hash, now, address.map(|address| address.to_string())],
        )?;
        Ok(())
    }

    /// Check whether a session is still valid at the given time.
    pub fn session_valid(&self, secret: &str, now: i64) -> anyhow::Result<bool> {
        Ok(self.session_expiry(secret, now)?.is_some())
    }

    pub(crate) fn session_expiry(&self, secret: &str, now: i64) -> anyhow::Result<Option<i64>> {
        Ok(self
            .0
            .query_row(
                "SELECT expires_at FROM sessions WHERE hash = ?1 AND expires_at > ?2",
                params![hash(secret), now],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Remove one session with the links it minted, returning whether it existed.
    pub fn revoke(&mut self, secret: &str) -> anyhow::Result<bool> {
        let removed = self
            .0
            .execute("DELETE FROM sessions WHERE hash = ?1", [hash(secret)])?;
        Ok(removed != 0)
    }

    /// Removes all sessions and pending codes; returns (sessions, codes) removed.
    pub fn clear(&mut self) -> anyhow::Result<(usize, usize)> {
        let tx = self.write()?;
        // Codes first: removing a session takes its own with it, uncounted.
        let codes = tx.execute("DELETE FROM links", [])?;
        let sessions = tx.execute("DELETE FROM sessions", [])?;
        tx.commit()?;
        Ok((sessions, codes))
    }

    fn write(&mut self) -> rusqlite::Result<Transaction<'_>> {
        self.0
            .transaction_with_behavior(TransactionBehavior::Immediate)
    }
}

/// Create the session of `browser`, which proved it may enter, and drop those
/// beyond 64; returns its secret and expiry.
fn open_session(
    tx: &Transaction<'_>,
    browser: &Newcomer,
    opening: Opening,
    now: i64,
) -> anyhow::Result<(String, i64)> {
    let session = secret()?;
    let expires_at = now.saturating_add(SESSION_TTL);
    tx.execute(
        "INSERT INTO sessions
             (hash, id, name, opened_with, opened_from, last_from, created_at, last_used_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?6, ?7)",
        params![
            hash(&session),
            secret()?,
            browser.name,
            opening.as_str(),
            browser.address.map(|address| address.to_string()),
            now,
            expires_at
        ],
    )?;
    tx.execute_batch(
        "DELETE FROM sessions WHERE rowid IN (
            SELECT rowid FROM sessions ORDER BY created_at DESC, rowid DESC LIMIT -1 OFFSET 64
        );",
    )?;
    Ok((session, expires_at))
}

/// Remove every session but the one stored as `session_hash`, and every pending code; returns the
/// (sessions, codes) removed.
fn remove_others(
    tx: &Transaction<'_>,
    session_hash: &str,
    now: i64,
) -> rusqlite::Result<(usize, usize)> {
    prune(tx, now)?;
    let codes = tx.execute("DELETE FROM links", [])?;
    let sessions = tx.execute("DELETE FROM sessions WHERE hash <> ?1", [session_hash])?;
    Ok((sessions, codes))
}

fn prune(tx: &Transaction<'_>, now: i64) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM links WHERE expires_at <= ?1", [now])?;
    tx.execute("DELETE FROM sessions WHERE expires_at <= ?1", [now])?;
    Ok(())
}

fn live(tx: &Transaction<'_>, session_hash: &str, now: i64) -> rusqlite::Result<bool> {
    tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM sessions WHERE hash = ?1 AND expires_at > ?2)",
        params![session_hash, now],
        |row| row.get(0),
    )
}

/// Insert a new code, dropping those beyond 16: the ones browsers minted first, then the oldest.
fn mint(tx: &Transaction<'_>, minted_by: Option<&str>, now: i64) -> anyhow::Result<Link> {
    let link = Link {
        id: secret()?,
        code: secret()?,
        expires_at: now.saturating_add(CODE_TTL),
    };
    prune(tx, now)?;
    tx.execute(
        "INSERT INTO links (hash, id, minted_by, expires_at) VALUES (?1, ?2, ?3, ?4)",
        params![hash(&link.code), link.id, minted_by, link.expires_at],
    )?;
    tx.execute_batch(
        "DELETE FROM links WHERE rowid IN (
            SELECT rowid FROM links
            ORDER BY minted_by IS NULL DESC, expires_at DESC, rowid DESC LIMIT -1 OFFSET 16
        );",
    )?;
    Ok(link)
}

fn secret() -> anyhow::Result<String> {
    let mut bytes = [0; 32];
    getrandom::getrandom(&mut bytes)
        .map_err(|error| anyhow::anyhow!("credential randomness unavailable: {error}"))?;
    Ok(hex::encode(bytes))
}

/// `secret` as it is stored.
pub(crate) fn hash(secret: &str) -> String {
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

    // Given a browser whose request passed its credential check just before it was disconnected
    // When that request reaches the store
    // Then it mints, lists, cancels and disconnects nothing
    #[test]
    fn a_session_revoked_meanwhile_changes_nothing() {
        let (_dir, mut store) = setup();
        let mut pair = |now| {
            let code = store.mint_code(now).unwrap();
            store.exchange(&code, now).unwrap().unwrap().0
        };
        let (kept, gone) = (pair(10), pair(11));
        assert_eq!(store.disconnect_others(&kept, 12).unwrap(), Some((1, 0)));
        let Some(Minted::Link(link)) = store.mint_link(&kept, 13).unwrap() else {
            panic!("no link");
        };
        let id = store.list(&kept, 13).unwrap().unwrap().devices[0]
            .id
            .clone();
        assert!(store.mint_link(&gone, 13).unwrap().is_none());
        assert!(store.list(&gone, 13).unwrap().is_none());
        assert!(store.cancel_link(&gone, &link.id, 13).unwrap().is_none());
        assert!(store.disconnect(&gone, &id, 13).unwrap().is_none());
        assert!(store.disconnect_others(&gone, 13).unwrap().is_none());
        store.touch(&gone, None, 13).unwrap();
        let listed = store.list(&kept, 13).unwrap().unwrap();
        assert_eq!((listed.devices.len(), listed.links.len()), (1, 1));
        assert!(store.exchange(&link.code, 14).unwrap().is_some());
    }

    #[test]
    fn clear_removes_sessions_and_codes() {
        let (_dir, mut store) = setup();
        let code = store.mint_code(10).unwrap();
        let (session, _) = store.exchange(&code, 11).unwrap().unwrap();
        let pending = store.mint_code(12).unwrap();
        assert_eq!(store.clear().unwrap(), (1, 1));
        assert!(!store.session_valid(&session, 13).unwrap());
        assert!(store.exchange(&pending, 13).unwrap().is_none());
    }
}
