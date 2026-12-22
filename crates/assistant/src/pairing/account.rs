//! The one account a browser may sign in with: an e-mail and the hash of a password. Its row
//! exists only while the owner has the password turned on.
//!
//! Hashing takes too long to hold a transaction, so it is done between two calls: each change
//! names the account it was decided on, and does nothing once that is no longer the stored one.

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::{Newcomer, Opening, PairingStore, live, open_session, remove_others};

/// How long after a link of the command line opened a browser it may replace a forgotten password.
/// The session lasts 30 days: a right as long would leave the password without protection against
/// whoever finds that browser open.
pub const REPLACE_TTL: i64 = 10 * 60 * 1000;

/// No `Debug`, so that it cannot be logged by accident.
#[derive(Clone, Eq, PartialEq)]
pub struct Account {
    pub email: String,
    /// The PHC string of the password.
    pub hash: String,
}

/// What a connected browser may do with the account.
pub struct Access {
    pub account: Option<Account>,
    /// Milliseconds during which this browser, opened by a link of the command line, may still
    /// replace the password without the current one; `None` without that right.
    pub replace_left: Option<i64>,
}

/// Why a browser may change the stored account.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Proof {
    /// It gave the current password, or there was none to replace.
    Password,
    /// The right a link of the command line gives: used up by the change.
    TerminalLink,
}

/// What became of a request to set or erase the account.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountChange {
    /// The other browsers and the pending codes removed with the previous password.
    Done { sessions: usize, codes: usize },
    /// The account is no longer the one the request was decided on.
    Changed,
    /// The right to replace it ended, or was used, since the request was decided.
    RightOver,
}

impl PairingStore {
    /// The account, `None` while the password is off.
    pub fn account(&self) -> anyhow::Result<Option<Account>> {
        Ok(stored(&self.0)?)
    }

    /// Open a session for a browser that gave the password of `account`; returns its secret, `None`
    /// once the account changed. Otherwise a password replaced while the old one was being checked
    /// would still let a browser in, after all were disconnected.
    pub fn open_with_password(
        &mut self,
        account: &Account,
        browser: &Newcomer,
        now: i64,
    ) -> anyhow::Result<Option<String>> {
        let tx = self.write()?;
        if stored(&tx)?.as_ref() != Some(account) {
            return Ok(None);
        }
        super::prune(&tx, now)?;
        let (secret, _) = open_session(&tx, browser, Opening::Password, now)?;
        tx.commit()?;
        Ok(Some(secret))
    }

    /// The account as the browser holding `session` may manage it; `None` once that session is
    /// revoked.
    pub fn account_access(&mut self, session: &str, now: i64) -> anyhow::Result<Option<Access>> {
        let session = super::hash(session);
        let tx = self.write()?;
        if !live(&tx, &session, now)? {
            return Ok(None);
        }
        Ok(Some(Access {
            account: stored(&tx)?,
            replace_left: replace_left(&tx, &session, now)?,
        }))
    }

    /// Store `next` in place of `previous`, for the browser holding `session`; `None` once that
    /// session is revoked. Replacing an account needs `proof`, disconnects every other browser and
    /// cancels every pending code; turning the password on disconnects nobody.
    pub fn set_account(
        &mut self,
        session: &str,
        previous: Option<&Account>,
        next: &Account,
        proof: Proof,
        now: i64,
    ) -> anyhow::Result<Option<AccountChange>> {
        let session = super::hash(session);
        let tx = self.write()?;
        if !live(&tx, &session, now)? {
            return Ok(None);
        }
        if stored(&tx)?.as_ref() != previous {
            return Ok(Some(AccountChange::Changed));
        }
        if previous.is_some() && !accepted(&tx, &session, proof, now)? {
            return Ok(Some(AccountChange::RightOver));
        }
        tx.execute(
            "INSERT INTO password_account (id, email, hash) VALUES (1, ?1, ?2)
             ON CONFLICT (id) DO UPDATE SET email = excluded.email, hash = excluded.hash",
            params![next.email, next.hash],
        )?;
        let (sessions, codes) = if previous.is_some() {
            remove_others(&tx, &session, now)?
        } else {
            (0, 0)
        };
        tx.commit()?;
        Ok(Some(AccountChange::Done { sessions, codes }))
    }

    /// Turn the password off, for the browser holding `session` and with `proof`: `account` is
    /// erased and connected browsers stay. `None` once `session` is revoked.
    pub fn remove_account(
        &mut self,
        session: &str,
        account: &Account,
        proof: Proof,
        now: i64,
    ) -> anyhow::Result<Option<AccountChange>> {
        let session = super::hash(session);
        let tx = self.write()?;
        if !live(&tx, &session, now)? {
            return Ok(None);
        }
        if stored(&tx)?.as_ref() != Some(account) {
            return Ok(Some(AccountChange::Changed));
        }
        if !accepted(&tx, &session, proof, now)? {
            return Ok(Some(AccountChange::RightOver));
        }
        tx.execute("DELETE FROM password_account", [])?;
        tx.commit()?;
        Ok(Some(AccountChange::Done {
            sessions: 0,
            codes: 0,
        }))
    }
}

/// Whether `proof` still holds in the transaction that writes; the terminal's right is used up.
pub(super) fn accepted(
    tx: &Transaction<'_>,
    session_hash: &str,
    proof: Proof,
    now: i64,
) -> rusqlite::Result<bool> {
    if proof == Proof::Password {
        return Ok(true);
    }
    if replace_left(tx, session_hash, now)?.is_none() {
        return Ok(false);
    }
    tx.execute(
        "UPDATE browser_openings SET used = 1 WHERE hash = ?1",
        [session_hash],
    )?;
    Ok(true)
}

/// See [`Access::replace_left`]. A session dated later than `now` gives no right: the clock was set
/// back, and the ten minutes could last for as long.
fn replace_left(db: &Connection, session_hash: &str, now: i64) -> rusqlite::Result<Option<i64>> {
    let opened: Option<i64> = db
        .query_row(
            "SELECT s.created_at FROM browser_sessions s JOIN browser_openings o ON o.hash = s.hash
             WHERE s.hash = ?1 AND o.way = ?2 AND o.used = 0",
            params![session_hash, Opening::TerminalLink.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(opened
        .map(|opened| (now.saturating_sub(opened), REPLACE_TTL))
        .filter(|(age, ttl)| (0..*ttl).contains(age))
        .map(|(age, ttl)| ttl - age))
}

pub(super) fn stored(db: &Connection) -> rusqlite::Result<Option<Account>> {
    db.query_row("SELECT email, hash FROM password_account", [], |row| {
        Ok(Account {
            email: row.get(0)?,
            hash: row.get(1)?,
        })
    })
    .optional()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(hash: &str) -> Account {
        Account {
            email: "owner@example.org".into(),
            hash: hash.into(),
        }
    }

    fn setup() -> (tempfile::TempDir, PairingStore, String) {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairingStore::open(&dir.path().join("browser.db")).unwrap();
        let code = store.mint_code(10).unwrap();
        let (session, _) = store.exchange(&code, 10).unwrap().unwrap();
        store
            .set_account(&session, None, &account("first"), Proof::Password, 10)
            .unwrap();
        (dir, store, session)
    }

    // Given a password being checked, or a change being prepared
    // When the account is replaced before that ends
    // Then the old password opens nothing, and the late change does nothing
    #[test]
    fn what_was_decided_on_a_replaced_account_does_nothing() {
        let (_dir, mut store, session) = setup();
        let (first, second) = (account("first"), account("second"));
        assert!(
            store
                .open_with_password(&first, &Newcomer::default(), 11)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            store
                .set_account(&session, Some(&first), &second, Proof::Password, 12)
                .unwrap(),
            Some(AccountChange::Done {
                sessions: 1,
                codes: 0
            })
        );
        assert!(
            store
                .open_with_password(&first, &Newcomer::default(), 13)
                .unwrap()
                .is_none()
        );
        for previous in [None, Some(&first)] {
            let late = store
                .set_account(&session, previous, &account("third"), Proof::Password, 13)
                .unwrap();
            assert_eq!(late, Some(AccountChange::Changed));
        }
        assert_eq!(
            store
                .remove_account(&session, &first, Proof::Password, 13)
                .unwrap(),
            Some(AccountChange::Changed)
        );
        assert!(store.account().unwrap() == Some(second));
    }

    // Given a browser whose request passed its credential check just before it was disconnected
    // When that request reaches the account
    // Then it reads and changes nothing
    #[test]
    fn a_session_revoked_meanwhile_manages_nothing() {
        let (_dir, mut store, session) = setup();
        let first = account("first");
        store.revoke(&session).unwrap();
        assert!(store.account_access(&session, 11).unwrap().is_none());
        let set = store
            .set_account(
                &session,
                Some(&first),
                &account("second"),
                Proof::Password,
                11,
            )
            .unwrap();
        assert!(set.is_none());
        assert!(
            store
                .remove_account(&session, &first, Proof::Password, 11)
                .unwrap()
                .is_none()
        );
        assert!(store.account().unwrap() == Some(first));
    }

    // Given a change decided while the terminal's right was live
    // When it is written after the ten minutes, or after another change used the right
    // Then it does nothing; with the current password it is written at any time
    #[test]
    fn the_terminals_right_is_checked_where_the_change_is_written() {
        let (first, second) = (account("first"), account("second"));
        let (_dir, mut store, session) = setup();
        let right = Proof::TerminalLink;
        let end = 10 + REPLACE_TTL;
        for (previous, now) in [(&first, end), (&first, 9)] {
            let late = store
                .set_account(&session, Some(previous), &second, right, now)
                .unwrap();
            assert_eq!(late, Some(AccountChange::RightOver));
            let late = store
                .remove_account(&session, previous, right, now)
                .unwrap();
            assert_eq!(late, Some(AccountChange::RightOver));
        }
        let done = Some(AccountChange::Done {
            sessions: 0,
            codes: 0,
        });
        let used = store
            .set_account(&session, Some(&first), &second, right, end - 1)
            .unwrap();
        assert_eq!(used, done);
        let again = store
            .set_account(&session, Some(&second), &first, right, end - 1)
            .unwrap();
        assert_eq!(again, Some(AccountChange::RightOver));
        assert!(store.account().unwrap() == Some(second.clone()));
        let current = store
            .set_account(&session, Some(&second), &first, Proof::Password, end + 1)
            .unwrap();
        assert_eq!(current, done);
    }
}
