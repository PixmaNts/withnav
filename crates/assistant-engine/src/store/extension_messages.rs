//! What rendez-vous tell the owner (`extension_message.sql`).

#![allow(clippy::disallowed_macros)]

use assistant_api::web::{NoticeExtension, NoticeItem, Party};
use rusqlite::{OptionalExtension, Row, params};

use super::{Store, StoreError};

/// A message an extension's rendez-vous published.
#[derive(Clone, Debug)]
pub struct Posted {
    pub key: String,
    pub extension: String,
    pub extension_title: String,
    pub meeting: String,
    pub title: String,
    pub text: String,
    /// When the rendez-vous published it, in milliseconds, and in which version.
    pub published: i64,
    pub version: i64,
    /// Telegram reached him then.
    pub send: bool,
}

/// One message still to send on Telegram.
#[derive(Clone, Debug)]
pub struct Outgoing {
    pub id: i64,
    pub extension: String,
    pub extension_title: String,
    pub title: String,
    pub text: String,
    pub created_ms: i64,
}

/// What became of a send.
#[derive(Clone, Copy, Debug)]
pub enum Sending {
    Sent,
    /// Refused before anything reached him: tried again, a few times.
    Again,
    /// The reply was lost: it may have reached him, so it is not sent again.
    Unknown,
    /// Not to be sent: too old, or its extension is no longer in service.
    Dropped,
}

/// What must still hold of a message `m` for it to leave: unread, its extension not silenced, the
/// version that wrote it in service (which also means the same installation and a rendez-vous that
/// writes) and that rendez-vous not paused.
const MAY_LEAVE: &str = "m.acknowledged_at IS NULL
    AND NOT EXISTS(SELECT 1 FROM extension_silenced s WHERE s.extension_id=m.extension_id)
    AND EXISTS(SELECT 1 FROM extension e WHERE e.id=m.extension_id AND e.state='enabled'
      AND e.active_version=m.version)
    AND NOT EXISTS(SELECT 1 FROM mission_meeting mm WHERE mm.extension_id=m.extension_id
      AND mm.name=m.meeting AND mm.paused=1)";

/// The sends tried of a message Telegram refuses.
const ATTEMPTS: i64 = 5;

fn notice(row: &Row<'_>) -> rusqlite::Result<NoticeItem> {
    let extension = NoticeExtension {
        id: row.get(1)?,
        title: row.get(2)?,
    };
    let at = super::views::instant(row, 5)?.unwrap_or_default();
    let occurrences: i64 = row.get(6)?;
    Ok(NoticeItem {
        id: format!("m{}", row.get::<_, i64>(0)?),
        timer_id: String::new(),
        label: row.get(3)?,
        due_at: at.clone(),
        fired_at: at,
        occurrences: occurrences.unsigned_abs(),
        created_by: Party {
            kind: "extension".to_owned(),
            id: Some(extension.id.clone()),
        },
        conversation: None,
        acknowledged_at: super::views::instant(row, 7)?,
        extension: Some(extension),
        text: Some(row.get(4)?),
    })
}

const SELECT: &str = "SELECT id, extension_id, extension_title, title, body, created_at, \
     occurrences, acknowledged_at FROM extension_message";

impl Store {
    /// Writes `message` once, whatever hands it over again. One the owner silenced writes nothing.
    pub(crate) async fn post_message(&self, message: Posted, now: i64) -> Result<(), StoreError> {
        self.write(move |tx| {
            let ignored: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM extension_silenced WHERE extension_id=?1)
                    OR EXISTS(SELECT 1 FROM extension_message WHERE key=?2)",
                [&message.extension, &message.key],
                |row| row.get(0),
            )?;
            if ignored {
                return Ok(());
            }
            let unread: Option<(i64, i64)> = tx
                .query_row(
                    "SELECT id, occurrences FROM extension_message
                     WHERE extension_id=?1 AND meeting=?2 AND acknowledged_at IS NULL",
                    [&message.extension, &message.meeting],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((id, _)) = unread {
                tx.execute(
                    "UPDATE extension_message SET acknowledged_at=?2,
                       telegram=CASE telegram WHEN 'waiting' THEN 'dropped' ELSE telegram END
                     WHERE id=?1",
                    params![id, now],
                )?;
            }
            tx.execute(
                "INSERT INTO extension_message(key, extension_id, extension_title, meeting, title,
                   body, created_at, occurrences, version, telegram)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9, CASE WHEN ?10 AND EXISTS(
                   SELECT 1 FROM extension WHERE id=?2 AND active_version=?9)
                   THEN 'waiting' ELSE 'dropped' END)",
                params![
                    message.key,
                    message.extension,
                    message.extension_title,
                    message.meeting,
                    message.title,
                    message.text,
                    message.published,
                    unread.map_or(1, |(_, had)| had + 1),
                    message.version,
                    message.send
                ],
            )?;
            Ok(())
        })
        .await
    }

    pub(crate) fn message_notices(&self, unread_only: bool) -> Result<Vec<NoticeItem>, StoreError> {
        self.read(|tx| {
            tx.prepare(&format!(
                "{SELECT} WHERE ?1 = 0 OR acknowledged_at IS NULL
                 ORDER BY created_at DESC, id DESC LIMIT 200"
            ))?
            .query_map([i64::from(unread_only)], notice)?
            .collect()
        })
    }

    pub(crate) async fn acknowledge_message(
        &self,
        id: i64,
        now: i64,
    ) -> Result<Option<NoticeItem>, StoreError> {
        self.write(move |tx| {
            tx.execute(
                "UPDATE extension_message SET acknowledged_at=?2
                 WHERE id=?1 AND acknowledged_at IS NULL",
                params![id, now],
            )?;
            tx.query_row(&format!("{SELECT} WHERE id=?1"), [id], notice)
                .optional()
        })
        .await
    }

    /// The unread messages still to send, oldest first.
    pub(crate) fn waiting_messages(&self) -> Result<Vec<Outgoing>, StoreError> {
        self.read(|tx| {
            tx.prepare(
                "SELECT id, extension_id, extension_title, title, body, created_at
                 FROM extension_message
                 WHERE telegram='waiting' AND acknowledged_at IS NULL ORDER BY created_at, id",
            )?
            .query_map([], |row| {
                Ok(Outgoing {
                    id: row.get(0)?,
                    extension: row.get(1)?,
                    extension_title: row.get(2)?,
                    title: row.get(3)?,
                    text: row.get(4)?,
                    created_ms: row.get(5)?,
                })
            })?
            .collect()
        })
    }

    /// The messages of `extension` that left, or may have, since `since`.
    pub(crate) fn messages_sent(&self, extension: &str, since: i64) -> Result<usize, StoreError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT count(*) FROM extension_message WHERE extension_id=?1 AND sent_at > ?2",
                params![extension, since],
                |row| row.get::<_, i64>(0),
            )
        })
        .map(|count| usize::try_from(count).unwrap_or(usize::MAX))
    }

    /// Whether the message `id`, claimed already, may still leave: asked again before a retry.
    pub(crate) fn may_still_leave(&self, id: i64) -> Result<bool, StoreError> {
        self.read(|tx| {
            tx.query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM extension_message AS m
                       WHERE m.id=?1 AND m.telegram='sending' AND {MAY_LEAVE})"
                ),
                [id],
                |row| row.get(0),
            )
        })
    }

    /// Writes that message `id` is about to leave, if [`MAY_LEAVE`] holds; `false` otherwise, and
    /// it waits no longer.
    pub(crate) async fn claim_message(&self, id: i64, now: i64) -> Result<bool, StoreError> {
        self.write(move |tx| {
            let claimed = tx.execute(
                &format!(
                    "UPDATE extension_message AS m SET telegram='sending', sent_at=?2,
                   attempts=attempts+1
                 WHERE id=?1 AND telegram='waiting' AND acknowledged_at IS NULL
                   AND {MAY_LEAVE}"
                ),
                params![id, now],
            )? == 1;
            if !claimed {
                tx.execute(
                    "UPDATE extension_message SET telegram='dropped'
                     WHERE id=?1 AND telegram='waiting'",
                    [id],
                )?;
            }
            Ok(claimed)
        })
        .await
    }

    pub(crate) async fn message_came_to(&self, id: i64, came: Sending) -> Result<(), StoreError> {
        self.write(move |tx| {
            match came {
                Sending::Sent => tx.execute(
                    "UPDATE extension_message SET telegram='sent' WHERE id=?1",
                    [id],
                )?,
                Sending::Unknown => tx.execute(
                    "UPDATE extension_message SET telegram='failed' WHERE id=?1",
                    [id],
                )?,
                Sending::Dropped => tx.execute(
                    "UPDATE extension_message SET telegram='dropped', sent_at=NULL WHERE id=?1",
                    [id],
                )?,
                Sending::Again => tx.execute(
                    "UPDATE extension_message AS m SET sent_at=NULL, telegram=CASE
                       WHEN EXISTS(SELECT 1 FROM extension_silenced s
                         WHERE s.extension_id=m.extension_id) THEN 'dropped'
                       WHEN attempts < ?2 THEN 'waiting' ELSE 'failed' END
                     WHERE id=?1",
                    params![id, ATTEMPTS],
                )?,
            };
            Ok(())
        })
        .await
    }

    pub(crate) async fn silence_extension(
        &self,
        id: String,
        silenced: bool,
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            if silenced {
                tx.execute(
                    "INSERT OR IGNORE INTO extension_silenced(extension_id) VALUES (?1)",
                    [&id],
                )?;
                tx.execute(
                    "UPDATE extension_message SET telegram='dropped'
                     WHERE extension_id=?1 AND telegram='waiting'",
                    [&id],
                )?;
            } else {
                tx.execute(
                    "DELETE FROM extension_silenced WHERE extension_id=?1",
                    [&id],
                )?;
            }
            Ok(())
        })
        .await
    }

    pub(crate) fn silenced(&self, id: &str) -> Result<bool, StoreError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM extension_silenced WHERE extension_id=?1)",
                [id],
                |row| row.get(0),
            )
        })
    }

    /// Whether the last message of this rendez-vous may not have reached Telegram.
    pub(crate) fn message_not_sent(&self, id: &str, meeting: &str) -> Result<bool, StoreError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT coalesce((SELECT telegram IN ('sending','failed') FROM extension_message
                   WHERE extension_id=?1 AND meeting=?2 ORDER BY id DESC LIMIT 1), 0)",
                [id, meeting],
                |row| row.get(0),
            )
        })
    }
}
