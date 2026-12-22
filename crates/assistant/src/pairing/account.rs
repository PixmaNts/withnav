//! The one account a browser may sign in with: an e-mail and the hash of a password. Its row
//! exists only while the owner has the password turned on.
//!
//! Hashing takes too long to hold a transaction, so it is done between two calls: each change
//! names the account it was decided on, and does nothing once that is no longer the stored one.

use rusqlite::{Connection, OptionalExtension, params};

use super::{Opening, PairingStore, live, open_session, remove_others};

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
    /// The browser was opened by a link of the command line: whoever holds the machine may
    /// replace a forgotten password.
    pub from_terminal: bool,
}

/// What became of a request to set the account.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountSet {
    /// The other browsers and the pending codes removed with the previous password.
    Done { sessions: usize, codes: usize },
    /// The account is no longer the one the request was decided on.
    Changed,
}

impl PairingStore {
    /// The account, `None` while the password is off.
    pub fn account(&self) -> anyhow::Result<Option<Account>> {
        Ok(stored(&self.0)?)
    }

    /// Open a session for a browser that gave the password of `account`, listed under `name`;
    /// returns its secret, `None` once the account changed. Otherwise a password replaced while the
    /// old one was being checked would still let a browser in, after all were disconnected.
    pub fn open_with_password(
        &mut self,
        account: &Account,
        name: Option<&str>,
        now: i64,
    ) -> anyhow::Result<Option<String>> {
        let tx = self.write()?;
        if stored(&tx)?.as_ref() != Some(account) {
            return Ok(None);
        }
        super::prune(&tx, now)?;
        let (secret, _) = open_session(&tx, name, Opening::Password, now)?;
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
        let way: Option<String> = tx
            .query_row(
                "SELECT way FROM browser_openings WHERE hash = ?1",
                [&session],
                |row| row.get(0),
            )
            .optional()?;
        Ok(Some(Access {
            account: stored(&tx)?,
            from_terminal: way.is_some_and(|way| way == Opening::TerminalLink.as_str()),
        }))
    }

    /// Store `next` in place of `previous`, for the browser holding `session`; `None` once that
    /// session is revoked. Replacing an account disconnects every other browser and cancels every
    /// pending code; turning the password on disconnects nobody.
    pub fn set_account(
        &mut self,
        session: &str,
        previous: Option<&Account>,
        next: &Account,
        now: i64,
    ) -> anyhow::Result<Option<AccountSet>> {
        let session = super::hash(session);
        let tx = self.write()?;
        if !live(&tx, &session, now)? {
            return Ok(None);
        }
        if stored(&tx)?.as_ref() != previous {
            return Ok(Some(AccountSet::Changed));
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
        Ok(Some(AccountSet::Done { sessions, codes }))
    }

    /// Turn the password off, for the browser holding `session`: `account` is erased and connected
    /// browsers stay. Returns whether it was still the stored one; `None` once `session` is
    /// revoked.
    pub fn remove_account(
        &mut self,
        session: &str,
        account: &Account,
        now: i64,
    ) -> anyhow::Result<Option<bool>> {
        let tx = self.write()?;
        if !live(&tx, &super::hash(session), now)? {
            return Ok(None);
        }
        let removed = tx.execute(
            "DELETE FROM password_account WHERE email = ?1 AND hash = ?2",
            params![account.email, account.hash],
        )? != 0;
        tx.commit()?;
        Ok(Some(removed))
    }
}

fn stored(db: &Connection) -> rusqlite::Result<Option<Account>> {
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
            .set_account(&session, None, &account("first"), 10)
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
                .open_with_password(&first, None, 11)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            store
                .set_account(&session, Some(&first), &second, 12)
                .unwrap(),
            Some(AccountSet::Done {
                sessions: 1,
                codes: 0
            })
        );
        assert!(
            store
                .open_with_password(&first, None, 13)
                .unwrap()
                .is_none()
        );
        for previous in [None, Some(&first)] {
            let late = store
                .set_account(&session, previous, &account("third"), 13)
                .unwrap();
            assert_eq!(late, Some(AccountSet::Changed));
        }
        assert_eq!(
            store.remove_account(&session, &first, 13).unwrap(),
            Some(false)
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
            .set_account(&session, Some(&first), &account("second"), 11)
            .unwrap();
        assert!(set.is_none());
        assert!(
            store
                .remove_account(&session, &first, 11)
                .unwrap()
                .is_none()
        );
        assert!(store.account().unwrap() == Some(first));
    }
}
