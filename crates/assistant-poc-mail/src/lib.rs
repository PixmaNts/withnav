//! PROTOTYPE mail reading for `assistant-poc`: several Thunderbird (account, folder) sources read
//! through the read-only [`ThunderbirdSource`], merged into one list with one
//! entry per message.
//!
//! Every source goes through `ThunderbirdSource::recent_read_only`, which only ever calls
//! `listAccounts`, `listFolders`, `searchMessages` and `getMessage`, and one message is fetched
//! again through `ThunderbirdSource::message_read_only` (`listAccounts`, `listFolders`,
//! `getMessage`); this crate dispatches no MCP tool of its own.

pub mod mail;
pub mod mailbox;

use std::collections::HashSet;

use mail::{LocatedMail, Mail, MailError, ThunderbirdConfig, ThunderbirdSource};
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;

/// Most sources one config may list: each source is a separate Thunderbird read and up to `limit`
/// model calls per manual read.
pub const MAX_SOURCES: usize = 10;

/// The mail sources to read, in the order the config lists them. That order decides which account
/// a message found in several sources is shown under.
#[derive(Clone)]
pub struct MailConfig {
    sources: Vec<ThunderbirdConfig>,
}

// The MCP declaration can hold a command line or an endpoint; never print it.
impl std::fmt::Debug for MailConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MailConfig")
            .field("sources", &self.sources.len())
            .finish_non_exhaustive()
    }
}

/// Why a mail config file was refused. Messages never quote the file.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("the mail config is not valid JSON or has unknown or missing fields")]
    Shape,
    #[error("the mail config lists no account")]
    NoAccounts,
    #[error("the mail config lists more than {MAX_SOURCES} accounts")]
    TooManyAccounts,
    #[error("the mail config has an empty account_id or folder_path")]
    EmptyField,
    #[error("the mail config lists the same account_id and folder_path twice")]
    DuplicateSource,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MultiConfig {
    mcp: Value,
    accounts: Vec<AccountEntry>,
    overlap_days: Option<u16>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountEntry {
    account_id: String,
    folder_path: String,
}

impl MailConfig {
    /// Parses either the original one-account file (`account_id`, `folder_path`, `mcp`, optional
    /// `overlap_days`) or the multi-account file (`mcp`, `accounts`: a list of `account_id` and
    /// `folder_path`, optional `overlap_days`). Both refuse unknown fields.
    pub fn parse(raw: &[u8]) -> Result<Self, ConfigError> {
        let value: Value = serde_json::from_slice(raw).map_err(|_| ConfigError::Shape)?;
        let sources = if value.get("accounts").is_some() {
            let multi: MultiConfig =
                serde_json::from_value(value).map_err(|_| ConfigError::Shape)?;
            multi
                .accounts
                .into_iter()
                .map(|entry| {
                    let mut one = json!({
                        "mcp": multi.mcp,
                        "account_id": entry.account_id,
                        "folder_path": entry.folder_path,
                    });
                    if let Some(days) = multi.overlap_days {
                        one["overlap_days"] = json!(days);
                    }
                    serde_json::from_value(one).map_err(|_| ConfigError::Shape)
                })
                .collect::<Result<Vec<ThunderbirdConfig>, _>>()?
        } else {
            vec![serde_json::from_value(value).map_err(|_| ConfigError::Shape)?]
        };
        if sources.is_empty() {
            return Err(ConfigError::NoAccounts);
        }
        if sources.len() > MAX_SOURCES {
            return Err(ConfigError::TooManyAccounts);
        }
        let mut seen = HashSet::new();
        for source in &sources {
            if source.account_id.trim().is_empty() || source.folder_path.trim().is_empty() {
                return Err(ConfigError::EmptyField);
            }
            if !seen.insert((&source.account_id, &source.folder_path)) {
                return Err(ConfigError::DuplicateSource);
            }
        }
        Ok(Self { sources })
    }

    /// `(account_id, folder_path)` of every source, in config order.
    pub fn sources(&self) -> impl Iterator<Item = (&str, &str)> {
        self.sources
            .iter()
            .map(|s| (s.account_id.as_str(), s.folder_path.as_str()))
    }

    /// The harness MCP declaration of the Thunderbird server: every source of one file shares
    /// it (the multi-account form has one `mcp`), and [`Self::parse`] refuses an empty list.
    /// It may hold a command line or an endpoint; never print it.
    pub fn mcp_declaration(&self) -> &Value {
        &self.sources[0].mcp
    }
}

/// Where a message was read and the exact id Thunderbird fetched it by, which may be a
/// Thunderbird-local id distinct from its RFC Message-ID: what [`fetch_body`] needs to fetch that
/// same message again. Private: kept in the prototype's state file, never shown, sent to the
/// model, logged or put in an error, since the folder path and the id can name the mailbox.
#[derive(Clone, PartialEq, Eq)]
pub struct Locator {
    pub account_id: String,
    pub folder_path: String,
    pub message: String,
}

impl std::fmt::Debug for Locator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Locator").finish_non_exhaustive()
    }
}

/// One message of a merged read.
#[derive(Clone, Debug)]
pub struct AccountMail {
    /// The account the message is shown under: the first source, in config order, that holds it.
    pub account_id: String,
    /// The identity used to de-duplicate, see [`dedup_key`].
    pub key: String,
    /// Where it was read from: the same source as `account_id`.
    pub locator: Locator,
    pub mail: Mail,
}

/// A source that could not be read; the whole read is abandoned.
#[derive(Debug, thiserror::Error)]
#[error("account {account_id}: {error}")]
pub struct ReadError {
    pub account_id: String,
    pub error: MailError,
}

/// The identity a message is de-duplicated and remembered under.
///
/// `ThunderbirdSource` names a message `tb:<len>:<account>:<len>:<folder>:<identity>`, where
/// `<identity>` is `rfc:<Message-ID>` when the server exposes an RFC Message-ID, else
/// `tb:<local id>`. An RFC Message-ID is global, so it alone is the key and the same message in
/// two accounts collapses to one entry. A Thunderbird-local id is only unique inside its folder,
/// so it keeps the full source-scoped name: collapsing two local ids from different accounts
/// would silently drop an unrelated message.
pub fn dedup_key(account_id: &str, folder_path: &str, message_id: &str) -> String {
    let prefix = format!(
        "tb:{}:{account_id}:{}:{folder_path}:",
        account_id.len(),
        folder_path.len()
    );
    match message_id.strip_prefix(&prefix) {
        Some(identity) if identity.starts_with("rfc:") => identity.to_owned(),
        _ => message_id.to_owned(),
    }
}

/// The public id of a mail whose de-duplication identity (see [`dedup_key`]) is `key`: what the
/// page, task links and answer citations name it by. The identity itself can hold an RFC
/// Message-ID or a Thunderbird account and folder, which the page is not shown; the id is a
/// domain-separated SHA-256 of it, so it is stable across restarts and servers, and the same for
/// a mail read again. `None` for a mail with no identity (only a mail rejected by an early
/// version), which therefore cannot be named.
pub fn public_id(key: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    if key.is_empty() {
        return None;
    }
    let digest = Sha256::new()
        .chain_update(b"withnav-assistant-poc public mail id v1\0")
        .chain_update(key.as_bytes())
        .finalize();
    // 128 bits: no collision among the mails one person reads.
    Some(format!("mail-{}", hex::encode(&digest[..16])))
}

/// Merges the reads of every source, given in config order: one entry per [`dedup_key`], taken
/// from the first source holding it, sorted by reception time then key so that the result does
/// not depend on the order a server returned messages in.
pub fn merge<'a>(
    reads: impl IntoIterator<Item = (&'a str, &'a str, Vec<LocatedMail>)>,
) -> Vec<AccountMail> {
    let mut seen = HashSet::new();
    let mut merged = Vec::new();
    for (account_id, folder_path, mails) in reads {
        for LocatedMail { mail, locator } in mails {
            let key = dedup_key(account_id, folder_path, &mail.message_id);
            if seen.insert(key.clone()) {
                merged.push(AccountMail {
                    account_id: account_id.to_owned(),
                    key,
                    locator: Locator {
                        account_id: account_id.to_owned(),
                        folder_path: folder_path.to_owned(),
                        message: locator,
                    },
                    mail,
                });
            }
        }
    }
    merged.sort_by(|a, b| (a.mail.received_at, &a.key).cmp(&(b.mail.received_at, &b.key)));
    merged
}

/// Reads up to `limit` recent messages from each source, one after the other, then merges them.
/// The first source that fails stops the read: nothing is returned, so the caller never acts on
/// a partial mailbox it cannot tell apart from a complete one.
pub async fn read_recent(
    config: &MailConfig,
    now: OffsetDateTime,
    days: u16,
    limit: usize,
) -> Result<Vec<AccountMail>, ReadError> {
    let mut reads = Vec::with_capacity(config.sources.len());
    for source in &config.sources {
        let failed = |error| ReadError {
            account_id: source.account_id.clone(),
            error,
        };
        let reader = ThunderbirdSource::start(source.clone()).map_err(failed)?;
        let result = reader.recent_read_only(now, days, limit).await;
        reader.shutdown().await;
        reads.push((
            source.account_id.as_str(),
            source.folder_path.as_str(),
            result.map_err(failed)?,
        ));
    }
    Ok(merge(reads))
}

/// Why one message could not be fetched again.
#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    /// The config no longer lists the account and folder the message was read from.
    #[error("the mail config no longer lists this message's account and folder")]
    NotConfigured,
    #[error(transparent)]
    Read(MailError),
}

/// Fetches the body of the message at `locator` again, read-only, from the source the config
/// lists with exactly its account and folder (see [`ThunderbirdSource::message_read_only`]).
/// Never looks for the message anywhere else.
pub async fn fetch_body(config: &MailConfig, locator: &Locator) -> Result<String, FetchError> {
    let source = config
        .sources
        .iter()
        .find(|s| s.account_id == locator.account_id && s.folder_path == locator.folder_path)
        .ok_or(FetchError::NotConfigured)?;
    let reader = ThunderbirdSource::start(source.clone()).map_err(FetchError::Read)?;
    let result = reader.message_read_only(&locator.message).await;
    reader.shutdown().await;
    result.map_err(FetchError::Read)
}

/// Inserts `item`, or replaces in place the entry with the same key, keeping its position.
/// Returns the index of the entry.
pub fn upsert<T>(items: &mut Vec<T>, item: T, key: impl Fn(&T) -> &str) -> usize {
    match items
        .iter()
        .position(|existing| key(existing) == key(&item))
    {
        Some(index) => {
            items[index] = item;
            index
        }
        None => {
            items.push(item);
            items.len() - 1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_ids_are_stable_opaque_and_absent_without_identity() {
        let id = public_id("rfc:inv@acme.test").unwrap();
        assert_eq!(id, public_id("rfc:inv@acme.test").unwrap());
        assert!(id.starts_with("mail-") && id.len() == 37, "{id}");
        assert!(!id.contains("acme"));
        assert_ne!(id, public_id("rfc:other@acme.test").unwrap());
        assert_eq!(public_id(""), None);
    }
    use time::macros::datetime;

    fn id(account: &str, folder: &str, identity: &str) -> String {
        format!(
            "tb:{}:{account}:{}:{folder}:{identity}",
            account.len(),
            folder.len()
        )
    }

    fn mail(message_id: String, at: OffsetDateTime, subject: &str) -> LocatedMail {
        // The locator is the identity's last part, as a server would give it.
        let locator = message_id.rsplit(':').next().unwrap().to_owned();
        LocatedMail {
            mail: Mail {
                message_id,
                received_at: at,
                sender: "s@test".into(),
                subject: subject.into(),
                body: String::new(),
            },
            locator,
        }
    }

    #[test]
    fn legacy_one_account_file_is_accepted_as_is() {
        let config = MailConfig::parse(
            br#"{"account_id":"a1","folder_path":"imap://a1/INBOX","mcp":{"command":["node","b.cjs"]}}"#,
        )
        .unwrap();
        assert_eq!(
            config.sources().collect::<Vec<_>>(),
            [("a1", "imap://a1/INBOX")]
        );
        assert_eq!(config.sources[0].overlap_days, 3);
    }

    #[test]
    fn multi_account_file_keeps_order_and_shared_settings() {
        let config = MailConfig::parse(
            br#"{"mcp":{"command":["node","b.cjs"]},"overlap_days":5,"accounts":[
                {"account_id":"a2","folder_path":"f2"},{"account_id":"a1","folder_path":"f1"},
                {"account_id":"a1","folder_path":"f3"}]}"#,
        )
        .unwrap();
        assert_eq!(
            config.sources().collect::<Vec<_>>(),
            [("a2", "f2"), ("a1", "f1"), ("a1", "f3")]
        );
        assert!(config.sources.iter().all(|s| s.overlap_days == 5));
        assert!(
            config
                .sources
                .iter()
                .all(|s| s.mcp["command"][1] == "b.cjs")
        );
    }

    #[test]
    fn invalid_files_are_refused() {
        let mcp = r#""mcp":{"command":["x"]}"#;
        let cases = [
            ("not json".to_owned(), ConfigError::Shape),
            (
                format!(r#"{{{mcp},"accounts":[]}}"#),
                ConfigError::NoAccounts,
            ),
            (
                format!(
                    r#"{{{mcp},"accounts":[{{"account_id":"a","folder_path":"f"}},{{"account_id":"a","folder_path":"f"}}]}}"#
                ),
                ConfigError::DuplicateSource,
            ),
            (
                format!(r#"{{{mcp},"accounts":[{{"account_id":" ","folder_path":"f"}}]}}"#),
                ConfigError::EmptyField,
            ),
            (
                format!(r#"{{{mcp},"accounts":[{{"account_id":"a","folder_path":"f","x":1}}]}}"#),
                ConfigError::Shape,
            ),
            (
                format!(
                    r#"{{{mcp},"account_id":"a","folder_path":"f","accounts":[{{"account_id":"a","folder_path":"f"}}]}}"#
                ),
                ConfigError::Shape,
            ),
            (format!(r#"{{{mcp},"account_id":"a"}}"#), ConfigError::Shape),
        ];
        for (raw, expected) in cases {
            assert_eq!(
                MailConfig::parse(raw.as_bytes()).err(),
                Some(expected),
                "{raw}"
            );
        }
        let many: Vec<_> = (0..=MAX_SOURCES)
            .map(|i| format!(r#"{{"account_id":"a{i}","folder_path":"f"}}"#))
            .collect();
        let raw = format!(r#"{{{mcp},"accounts":[{}]}}"#, many.join(","));
        assert_eq!(
            MailConfig::parse(raw.as_bytes()).err(),
            Some(ConfigError::TooManyAccounts)
        );
    }

    #[test]
    fn rfc_ids_are_global_and_local_ids_stay_scoped() {
        assert_eq!(dedup_key("a", "f", &id("a", "f", "rfc:x@y")), "rfc:x@y");
        let local = id("a", "f", "tb:17");
        assert_eq!(dedup_key("a", "f", &local), local);
        // A name from another source is never stripped.
        assert_eq!(
            dedup_key("b", "f", &id("a", "f", "rfc:x@y")),
            id("a", "f", "rfc:x@y")
        );
    }

    #[test]
    fn duplicate_is_kept_once_under_the_first_configured_account() {
        let t1 = datetime!(2026-12-01 10:00 UTC);
        let t2 = datetime!(2026-12-02 10:00 UTC);
        let merged = merge([
            (
                "a2",
                "f2",
                vec![
                    mail(id("a2", "f2", "rfc:dup@test"), t2, "copy in a2"),
                    mail(id("a2", "f2", "tb:1"), t1, "local a2"),
                ],
            ),
            (
                "a1",
                "f1",
                vec![
                    mail(id("a1", "f1", "rfc:dup@test"), t2, "copy in a1"),
                    mail(id("a1", "f1", "tb:1"), t1, "local a1"),
                    mail(id("a1", "f1", "rfc:only@test"), t1, "only a1"),
                ],
            ),
        ]);
        let view: Vec<_> = merged
            .iter()
            .map(|m| (m.account_id.as_str(), m.mail.subject.as_str()))
            .collect();
        assert_eq!(
            view,
            [
                ("a1", "only a1"),
                ("a1", "local a1"),
                ("a2", "local a2"),
                ("a2", "copy in a2"),
            ]
        );
        assert_eq!(merged[3].key, "rfc:dup@test");
        // Each entry keeps the source it is shown under, even for a shared local id.
        let sources: Vec<_> = merged
            .iter()
            .map(|m| {
                (
                    m.locator.account_id.as_str(),
                    m.locator.folder_path.as_str(),
                    m.locator.message.as_str(),
                )
            })
            .collect();
        assert_eq!(
            sources,
            [
                ("a1", "f1", "only@test"),
                ("a1", "f1", "1"),
                ("a2", "f2", "1"),
                ("a2", "f2", "dup@test"),
            ]
        );
        assert!(!format!("{:?}", merged[0].locator).contains("only@test"));
    }

    #[test]
    fn upsert_replaces_in_place_and_appends_new_keys() {
        let mut items = vec![("a", 1), ("b", 2)];
        assert_eq!(upsert(&mut items, ("a", 3), |i| i.0), 0);
        assert_eq!(upsert(&mut items, ("c", 4), |i| i.0), 2);
        assert_eq!(items, [("a", 3), ("b", 2), ("c", 4)]);
    }
}
