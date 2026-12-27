//! The one OpenID Connect provider a browser may sign in at, and the one identity it may do it
//! with. Its row exists once the owner saved the settings; `subject` is filled once linked. The
//! client's secret is not here but in the vault, with the client it was given for.
//!
//! Like for the password, what takes time (the provider's answers) is done between two calls: each
//! change names what it was decided on, and does nothing once that is no longer what is stored.

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use super::account::{Account, AccountChange, Proof, accepted, stored as stored_account};
use super::{Newcomer, Opening, PairingStore, live, open_session, remove_others};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Provider {
    /// The provider's address, exactly as it calls itself: the `iss` of its tokens.
    pub issuer: String,
    pub client_id: String,
    /// What the owner calls it.
    pub name: Option<String>,
    /// The `sub` of the owner there, `None` until linked. It means someone else for another issuer,
    /// and may for another client.
    pub subject: Option<String>,
}

impl Provider {
    /// A row of `issuer, client_id, name, subject`.
    pub(crate) fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            issuer: row.get(0)?,
            client_id: row.get(1)?,
            name: row.get(2)?,
            subject: row.get(3)?,
        })
    }

    pub fn same_client(&self, other: &Self) -> bool {
        self.issuer == other.issuer && self.client_id == other.client_id
    }
}

impl PairingStore {
    /// The provider, `None` while the owner set none.
    pub fn provider(&self) -> anyhow::Result<Option<Provider>> {
        Ok(stored(&self.0)?)
    }

    /// Store the settings of `next` in place of `previous`, for the browser holding `session`;
    /// `None` once that session is revoked. The linked identity stays with the same client and goes
    /// with another; changing the settings of a linked provider needs `proof`. `keep_secret` runs
    /// once all is checked and before the settings are committed: a refused change keeps no secret,
    /// and a crash in between leaves one that names a client the settings do not.
    pub fn set_provider(
        &mut self,
        session: &str,
        (previous, account): (Option<&Provider>, Option<&Account>),
        next: &Provider,
        proof: Proof,
        now: i64,
        keep_secret: impl FnOnce() -> anyhow::Result<()>,
    ) -> anyhow::Result<Option<AccountChange>> {
        let session = super::hash(session);
        let tx = self.write()?;
        if !live(&tx, &session, now)? {
            return Ok(None);
        }
        if stored(&tx)?.as_ref() != previous {
            return Ok(Some(AccountChange::Changed));
        }
        let linked = previous.is_some_and(|provider| provider.subject.is_some());
        if linked && let Some(refused) = refusal(&tx, &session, account, proof, now)? {
            return Ok(Some(refused));
        }
        let subject = previous
            .filter(|provider| provider.same_client(next))
            .and_then(|provider| provider.subject.as_deref());
        tx.execute(
            "INSERT INTO oidc_provider (id, issuer, client_id, name, subject)
             VALUES (1, ?1, ?2, ?3, ?4)
             ON CONFLICT (id) DO UPDATE SET issuer = excluded.issuer,
             client_id = excluded.client_id, name = excluded.name, subject = excluded.subject",
            params![next.issuer, next.client_id, next.name, subject],
        )?;
        keep_secret()?;
        tx.commit()?;
        Ok(Some(DONE))
    }

    /// Link `subject` as the owner's identity at `previous`, for the browser whose session is
    /// stored as `session_hash`; `None` once that session is revoked. Needs `proof`. In place of
    /// another identity, every other browser is disconnected and every pending code cancelled.
    pub fn link_identity(
        &mut self,
        session_hash: &str,
        (previous, account): (&Provider, Option<&Account>),
        subject: &str,
        proof: Proof,
        now: i64,
    ) -> anyhow::Result<Option<AccountChange>> {
        let tx = self.write()?;
        if !live(&tx, session_hash, now)? {
            return Ok(None);
        }
        if stored(&tx)?.as_ref() != Some(previous) {
            return Ok(Some(AccountChange::Changed));
        }
        if let Some(refused) = refusal(&tx, session_hash, account, proof, now)? {
            return Ok(Some(refused));
        }
        tx.execute("UPDATE oidc_provider SET subject = ?1", [subject])?;
        let replaced = previous
            .subject
            .as_deref()
            .is_some_and(|known| known != subject);
        let (sessions, codes) = if replaced {
            remove_others(&tx, session_hash, now)?
        } else {
            (0, 0)
        };
        tx.commit()?;
        Ok(Some(AccountChange::Done { sessions, codes }))
    }

    /// Forget the provider and the identity, for the browser holding `session` and with `proof`;
    /// connected browsers stay. `None` once `session` is revoked.
    pub fn remove_provider(
        &mut self,
        session: &str,
        (previous, account): (&Provider, Option<&Account>),
        proof: Proof,
        now: i64,
    ) -> anyhow::Result<Option<AccountChange>> {
        let session = super::hash(session);
        let tx = self.write()?;
        if !live(&tx, &session, now)? {
            return Ok(None);
        }
        if stored(&tx)?.as_ref() != Some(previous) {
            return Ok(Some(AccountChange::Changed));
        }
        if let Some(refused) = refusal(&tx, &session, account, proof, now)? {
            return Ok(Some(refused));
        }
        tx.execute("DELETE FROM oidc_provider", [])?;
        tx.commit()?;
        Ok(Some(DONE))
    }

    /// Open a session for a browser that proved to be `subject` at `provider`, listed as `browser`;
    /// returns its secret, `None` unless that is the identity linked now.
    pub fn open_with_identity(
        &mut self,
        provider: &Provider,
        subject: &str,
        browser: &Newcomer,
        now: i64,
    ) -> anyhow::Result<Option<String>> {
        let tx = self.write()?;
        let linked = stored(&tx)?.is_some_and(|known| {
            known.same_client(provider) && known.subject.as_deref() == Some(subject)
        });
        if !linked {
            return Ok(None);
        }
        super::prune(&tx, now)?;
        let (secret, _) = open_session(&tx, browser, Opening::Oidc, now)?;
        tx.commit()?;
        Ok(Some(secret))
    }
}

const DONE: AccountChange = AccountChange::Done {
    sessions: 0,
    codes: 0,
};

/// Why a change decided on `account` may not be written: with the password on, it needs what
/// changing the password does.
fn refusal(
    tx: &Transaction<'_>,
    session_hash: &str,
    account: Option<&Account>,
    proof: Proof,
    now: i64,
) -> rusqlite::Result<Option<AccountChange>> {
    if stored_account(tx)?.as_ref() != account {
        return Ok(Some(AccountChange::Changed));
    }
    let accepted = account.is_none() || accepted(tx, session_hash, proof, now)?;
    Ok((!accepted).then_some(AccountChange::RightOver))
}

fn stored(db: &Connection) -> rusqlite::Result<Option<Provider>> {
    db.query_row(
        "SELECT issuer, client_id, name, subject FROM oidc_provider",
        [],
        Provider::read,
    )
    .optional()
}

#[cfg(test)]
mod tests {
    use super::super::{REPLACE_TTL, hash};
    use super::*;

    fn provider(subject: Option<&str>) -> Provider {
        Provider {
            issuer: "https://auth.example".into(),
            client_id: "client".into(),
            name: None,
            subject: subject.map(str::to_owned),
        }
    }

    fn setup() -> (tempfile::TempDir, PairingStore, String, Account) {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PairingStore::open(&dir.path().join("browser.db")).unwrap();
        let code = store.mint_code(10).unwrap();
        let (session, _) = store.exchange(&code, 10).unwrap().unwrap();
        let account = Account {
            email: "owner@example.org".into(),
            hash: "hash".into(),
        };
        store
            .set_account(&session, None, &account, Proof::Password, 10)
            .unwrap();
        (dir, store, session, account)
    }

    // Given a link prepared with the right the terminal's link gives
    // When it is written after that right ended
    // Then nothing is linked; within it, it is, once
    #[test]
    fn the_terminals_right_is_checked_where_the_link_is_written() {
        let (_dir, mut store, session, account) = setup();
        let settings = provider(None);
        store
            .set_provider(
                &session,
                (None, Some(&account)),
                &settings,
                Proof::TerminalLink,
                10,
                || Ok(()),
            )
            .unwrap();
        let mut link = |previous: &Provider, subject: &str, now| {
            let on = (previous, Some(&account));
            store
                .link_identity(&hash(&session), on, subject, Proof::TerminalLink, now)
                .unwrap()
        };
        let end = 10 + REPLACE_TTL;
        assert_eq!(link(&settings, "me", end), Some(AccountChange::RightOver));
        assert_eq!(link(&settings, "me", end - 1), Some(DONE));
        assert_eq!(
            link(&provider(Some("me")), "other", end - 1),
            Some(AccountChange::RightOver)
        );
        assert_eq!(store.provider().unwrap(), Some(provider(Some("me"))));
    }

    // Given settings whose secret cannot be kept
    // When they are saved
    // Then the previous ones stay
    #[test]
    fn settings_are_not_written_without_their_secret() {
        let (_dir, mut store, session, account) = setup();
        let refused = store.set_provider(
            &session,
            (None, Some(&account)),
            &provider(None),
            Proof::Password,
            10,
            || anyhow::bail!("no vault"),
        );
        assert!(refused.is_err());
        assert_eq!(store.provider().unwrap(), None);
    }
}
